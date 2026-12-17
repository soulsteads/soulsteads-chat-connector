//! A one-job Telegram example: capture a private ping, exit, then reply later.
#[cfg(not(unix))]
fn main() {
    eprintln!("This example requires a Unix filesystem with private file permissions.");
    std::process::exit(1);
}

#[cfg(unix)]
mod unix {
    use soulsteads_chat_connector::telegram::Telegram;
    use std::{
        error::Error,
        fs::{self, File, OpenOptions},
        io::{self, Write},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        path::Path,
    };

    const JOB: &str = "pending";
    const ATTEMPTED: &str = "attempted";

    fn check_directory(directory: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o777 != 0o700 {
            return Err(io::Error::other("use a private directory with mode 0700"));
        }
        Ok(())
    }

    fn private_text(directory: &Path, name: &str) -> io::Result<String> {
        let file = directory.join(name);
        let metadata = fs::symlink_metadata(&file)?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
            return Err(io::Error::other(
                "expected a regular private file with mode 0600",
            ));
        }
        // This is an app-owned directory, not a place to import untrusted files.
        if metadata.len() > 4096 {
            return Err(io::Error::other("job file is too large"));
        }
        fs::read_to_string(file)
    }

    fn key(directory: &Path) -> Result<[u8; 32], Box<dyn Error>> {
        let hex = private_text(directory, "sealing-key")?;
        let hex = hex.trim();
        if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("sealing-key must contain 64 hexadecimal digits".into());
        }
        let mut bytes = [0; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..][..2], 16)?;
        }
        Ok(bytes)
    }

    fn create_private(directory: &Path, name: &str) -> io::Result<File> {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(directory.join(name))
    }

    fn save(directory: &Path, sealed: &str) -> io::Result<()> {
        let staged = directory.join(".staging");
        let mut file = create_private(directory, ".staging")?;
        let outcome = (|| {
            file.write_all(sealed.as_bytes())?;
            file.sync_all()?;
            // Publish the whole file without replacing a different job.
            fs::hard_link(&staged, directory.join(JOB))?;
            File::open(directory)?.sync_all()
        })();
        let _ = fs::remove_file(staged);
        outcome
    }

    fn mark_attempt(directory: &Path) -> io::Result<()> {
        match create_private(directory, ATTEMPTED) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(io::Error::other(
                    "already attempted; check Telegram before retrying",
                ));
            }
            result => result?.sync_all()?,
        }
        // Persist the attempt marker before performing any outbound request.
        File::open(directory)?.sync_all()
    }

    pub async fn run() -> Result<(), Box<dyn Error>> {
        let mut args = std::env::args_os().skip(1);
        let operation = args.next();
        let directory = args.next().map(std::path::PathBuf::from);
        let (Some(operation), Some(directory), None) = (operation, directory, args.next()) else {
            return Err("usage: telegram_deferred <capture|reply> <private-job-directory>".into());
        };
        check_directory(&directory)?;
        let key = key(&directory)?;
        let token = std::env::var("TELEGRAM_BOT_TOKEN")
            .map_err(|_| "set TELEGRAM_BOT_TOKEN privately in your environment")?;
        let bot = Telegram::new(token)?;
        match operation.to_str() {
            Some("capture") => {
                if directory.join(JOB).symlink_metadata().is_ok()
                    || directory.join(ATTEMPTED).symlink_metadata().is_ok()
                {
                    return Err("directory already holds a job; use a new private directory".into());
                }
                let owner = std::env::var("TELEGRAM_OWNER_ID")?
                    .parse::<u64>()?
                    .to_string();
                let mut offset = None;
                loop {
                    let batch = bot.poll(offset, 20).await?;
                    if let Some(event) = batch.messages.iter().find(|event| {
                        event.sender_id() == owner
                            && event.conversation_id() == owner
                            && event.text() == "ping"
                    }) {
                        save(&directory, &bot.seal_reply(event, &key)?)?;
                        println!("Saved one reply target. Run the reply command separately.");
                        // This sample owns only one job. A production app must
                        // checkpoint admitted jobs and the cursor together.
                        return Ok(());
                    }
                    offset = batch.next_offset.or(offset);
                }
            }
            Some("reply") => {
                let sealed = private_text(&directory, JOB)?;
                mark_attempt(&directory)?;
                let receipt = bot
                    .respond_to_sealed(&sealed, &key, "**pong after restart**")
                    .await?;
                println!(
                    "Telegram accepted the reply (message {}).",
                    receipt.message_id
                );
                Ok(())
            }
            _ => Err("usage: telegram_deferred <capture|reply> <private-job-directory>".into()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{
            process::Command,
            time::{SystemTime, UNIX_EPOCH},
        };

        #[test]
        fn reopen_in_new_process_and_refuse_a_second_attempt() {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir()
                .join(format!("deferred-example-{}-{unique}", std::process::id()));
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .unwrap();
            check_directory(&directory).unwrap();
            save(&directory, "sealed-fixture").unwrap();
            assert_eq!(
                save(&directory, "changed").unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "unix::tests::storage_child"])
                .env("SOULSTEADS_TEST_STORAGE_CHILD", &directory)
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "{}",
                String::from_utf8_lossy(&child.stdout)
            );
            assert!(directory.join(ATTEMPTED).exists(), "child did not run");
            assert!(
                mark_attempt(&directory)
                    .unwrap_err()
                    .to_string()
                    .contains("already attempted")
            );
            fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn storage_child() {
            let Some(path) = std::env::var_os("SOULSTEADS_TEST_STORAGE_CHILD") else {
                return;
            };
            let directory = Path::new(&path);
            assert_eq!(private_text(directory, JOB).unwrap(), "sealed-fixture");
            mark_attempt(directory).unwrap();
        }
    }
}

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    unix::run().await
}
