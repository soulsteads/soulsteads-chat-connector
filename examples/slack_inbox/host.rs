//! Trusted, application-owned local directory. All writers take the directory
//! lock; no lock is held over the network. Do not use a shared or remote volume.
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use soulsteads_chat_connector::slack::{Ingress, Slack};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Inbox {
    pub dir: PathBuf,
    pub team: String,
    pub app: String,
    pub sender: String,
    pub channel: String,
    pub key: [u8; 32],
}

#[derive(Debug, PartialEq)]
pub enum State {
    Pending,
    Unknown,
    Accepted(String),
}

pub fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

struct Job {
    id: String,
    file: File,
    target: String,
    created: u64,
    state: State,
}

impl Inbox {
    fn lock(&self) -> Result<File> {
        let meta = self.dir.symlink_metadata()?;
        if !meta.is_dir() || meta.mode() & 0o7777 != 0o700 {
            return Err("expected a private 0700 directory".into());
        }
        let dir = File::open(&self.dir)?;
        dir.lock()?;
        Ok(dir)
    }

    fn path(&self, event: &str) -> PathBuf {
        let digest = Sha256::digest(format!("slack:{}:{}:{event}", self.team, self.app));
        self.dir.join(format!("{digest:x}.job"))
    }

    // Bind the opaque SDK route to this host's event, current allowlist and age.
    fn signer(&self, event: &str, target: &str, created: u64) -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key)?;
        mac.update(&serde_json::to_vec(&(
            "ping-host-v1",
            &self.team,
            &self.app,
            event,
            &self.sender,
            &self.channel,
            created,
            target,
        ))?);
        Ok(mac)
    }

    /// Acknowledge only after successful return, including an identical replay.
    pub fn admit(&self, bot: &Slack, ts: &str, signature: &str, body: &[u8]) -> Result<bool> {
        let Ingress::Message(msg) = bot.event(ts, signature, body)? else {
            return Err("not a message".into());
        };
        if msg.text() != "ping"
            || msg.sender_id() != self.sender
            || msg.conversation_id() != self.channel
        {
            return Err("not an allowed ping".into());
        }
        let event = msg.event_id();
        let target = bot.seal_reply_in_context(&msg, &self.key)?;
        let dir = self.lock()?;
        let path = self.path(event);
        match path.symlink_metadata() {
            Ok(_) => {
                let job = self.read(event)?;
                if job.target != target {
                    return Err("conflicting event".into());
                }
                job.file.sync_all()?;
                dir.sync_all()?;
                return Ok(false);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let created = now()?;
        let tag: [u8; 32] = self
            .signer(event, &target, created)?
            .finalize()
            .into_bytes()
            .into();
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        writeln!(
            file,
            "{}",
            serde_json::to_string(&(event, created, target, tag))?
        )?;
        file.sync_all()?;
        dir.sync_all()?;
        Ok(true)
    }

    // Called with the directory lock. A partial line is never a pending job.
    fn read(&self, event: &str) -> Result<Job> {
        let job = self.read_path(self.path(event))?;
        if job.id != event {
            return Err("wrong job".into());
        }
        Ok(job)
    }

    fn read_path(&self, path: PathBuf) -> Result<Job> {
        let meta = path.symlink_metadata()?;
        if !meta.is_file()
            || meta.mode() & 0o7777 != 0o600
            || meta.nlink() != 1
            || meta.len() > 1024
        {
            return Err("invalid job file".into());
        }
        let mut file = OpenOptions::new().read(true).append(true).open(&path)?;
        let mut data = String::new();
        file.read_to_string(&mut data)?;
        let (header, tail) = data.split_once('\n').ok_or("incomplete job")?;
        let (id, created, target, tag): (String, u64, String, [u8; 32]) =
            serde_json::from_str(header)?;
        if self.path(&id) != path || header != serde_json::to_string(&(&id, created, &target, tag))?
        {
            return Err("invalid job identity".into());
        }
        self.signer(&id, &target, created)?.verify_slice(&tag)?;
        let state = match tail {
            "" => State::Pending,
            "attempted\n" => State::Unknown,
            _ => {
                let receipt = tail
                    .strip_prefix("attempted\naccepted ")
                    .and_then(|s| s.strip_suffix('\n'))
                    .filter(|s| valid_receipt(s))
                    .ok_or("invalid delivery record")?;
                State::Accepted(receipt.to_owned())
            }
        };
        Ok(Job {
            id,
            file,
            target,
            created,
            state,
        })
    }

    pub fn status(&self, event: &str) -> Result<State> {
        let _dir = self.lock()?;
        Ok(self.read(event)?.state)
    }

    pub fn list(&self) -> Result<Vec<(String, State)>> {
        let _dir = self.lock()?;
        let mut jobs = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "job") {
                let job = self.read_path(path)?;
                jobs.push((job.id, job.state));
            }
        }
        Ok(jobs)
    }

    pub async fn deliver(
        &self,
        event: &str,
        send: impl AsyncFnOnce(&str) -> Result<String>,
    ) -> Result<bool> {
        let Some(target) = self.claim(event)? else {
            return Ok(false);
        };
        let ts = send(&target).await?;
        self.confirm(event, &ts)?;
        Ok(true)
    }

    fn claim(&self, event: &str) -> Result<Option<String>> {
        let dir = self.lock()?;
        let mut job = self.read(event)?;
        if job.state != State::Pending {
            return Ok(None);
        }
        if now()?.checked_sub(job.created).is_none_or(|age| age > 300) {
            return Err("expired or future job".into());
        }
        job.file.write_all(b"attempted\n")?;
        job.file.sync_all()?;
        dir.sync_all()?;
        Ok(Some(job.target))
    }

    fn confirm(&self, event: &str, receipt: &str) -> Result<()> {
        let _dir = self.lock()?;
        let mut job = self.read(event)?;
        if job.state != State::Unknown || !valid_receipt(receipt) {
            return Err("unexpected receipt".into());
        }
        writeln!(job.file, "accepted {receipt}")?;
        job.file.sync_all()?;
        Ok(())
    }
}

fn valid_receipt(ts: &str) -> bool {
    ts.len() <= 32
        && ts.split_once('.').is_some_and(|(a, b)| {
            !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
        })
}

pub async fn run() -> Result<()> {
    let setting = |name: &str| env::var(name).map_err(|_| format!("missing or invalid {name}"));
    let mut key = [0; 32];
    let hex = setting("SLACK_INBOX_KEY_HEX")?;
    if hex.len() != 64 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("expected 32-byte hex key".into());
    }
    for (byte, pair) in key.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    let host = Inbox {
        dir: setting("SLACK_INBOX_DIR")?.into(),
        team: setting("SLACK_WORKSPACE_ID")?,
        app: setting("SLACK_APP_ID")?,
        sender: setting("SLACK_ALLOWED_USER")?,
        channel: setting("SLACK_ALLOWED_CHANNEL")?,
        key,
    };
    let bot = || -> Result<Slack> {
        Ok(Slack::new(
            setting("SLACK_BOT_TOKEN")?,
            setting("SLACK_SIGNING_SECRET")?,
            &host.team,
            &host.app,
        )?)
    };
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [op] if op == "admit" => {
            let mut body = Vec::new();
            std::io::stdin()
                .take(256 * 1024 + 1)
                .read_to_end(&mut body)?;
            let new = host.admit(
                &bot()?,
                &setting("SLACK_REQUEST_TIMESTAMP")?,
                &setting("SLACK_SIGNATURE")?,
                &body,
            )?;
            println!("{}", if new { "queued" } else { "duplicate" });
        }
        [op] if op == "list" => {
            for (id, state) in host.list()? {
                println!("{id} {state:?}");
            }
        }
        [op, id] if op == "status" => println!("{:?}", host.status(id)?),
        [op, id] if op == "reply" => {
            let bot = bot()?;
            if !host
                .deliver(id, async |target| {
                    Ok(bot
                        .reply_to_sealed(target, &host.key, "pong")
                        .await?
                        .message_id)
                })
                .await?
            {
                return Err("already attempted; check status".into());
            }
            println!("accepted");
        }
        _ => {
            return Err(
                "usage: slack_inbox admit | list | status EVENT_ID | reply EVENT_ID".into(),
            );
        }
    }
    Ok(())
}
