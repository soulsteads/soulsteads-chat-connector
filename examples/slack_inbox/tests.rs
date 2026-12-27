use super::host::*;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use soulsteads_chat_connector::slack::Slack;
use std::{
    fs,
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

fn inbox(path: PathBuf) -> Inbox {
    Inbox {
        dir: path,
        team: "T10".into(),
        app: "A20".into(),
        sender: "U50".into(),
        channel: "C40".into(),
        key: [7; 32],
    }
}

fn temp() -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("slack-inbox-{}-{id}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    dir
}

fn admit(host: &Inbox, user: &str, root: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let bot = Slack::new(["xoxb-", "fixture"].concat(), "fixture", "T10", "A20")?;
    let body = serde_json::json!({"type":"event_callback","team_id":"T10","api_app_id":"A20","event_id":"Ev30",
        "event":{"type":"message","text":"ping","channel":"C40","user":user,"ts":"168000.0002","thread_ts":root}}).to_string();
    let ts = now()?.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture").unwrap();
    mac.update(format!("v0:{ts}:{body}").as_bytes());
    let signature = format!("v0={:x}", mac.finalize().into_bytes());
    host.admit(&bot, &ts, &signature, body.as_bytes())
}

fn worker(host: &Inbox, mode: &str) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::subprocess", "--ignored"])
        .env("INBOX_TEST_DIR", &host.dir)
        .env("INBOX_TEST_MODE", mode)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[tokio::test]
#[ignore = "launched by the host recovery tests"]
async fn subprocess() {
    let host = inbox(std::env::var_os("INBOX_TEST_DIR").unwrap().into());
    let mode = std::env::var("INBOX_TEST_MODE").unwrap();
    if mode == "admit" {
        admit(&host, "U50", "168000.0001").unwrap();
        return;
    }
    host.deliver("Ev30", async |target| {
        assert!(target.starts_with("slack-reply-v1:T10:A20:C40:168000.0001:thread."));
        if mode == "before" {
            std::process::exit(71)
        }
        // Append once for every invocation of the simulated provider.
        let mut calls = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(host.dir.join("calls"))
            .unwrap();
        calls.write_all(b"!").unwrap();
        calls.sync_all().unwrap();
        if mode == "after" {
            std::process::exit(72)
        }
        Ok("123.456".to_owned())
    })
    .await
    .unwrap();
}

#[test]
fn concurrent_admission_and_delivery_survive_restarts() {
    let host = inbox(temp());
    assert!(admit(&host, "U51", "168000.0001").is_err());
    assert_eq!(fs::read_dir(&host.dir).unwrap().count(), 0);
    for mode in ["admit", "send"] {
        let mut first = worker(&host, mode);
        let mut second = worker(&host, mode);
        assert!(first.wait().unwrap().success());
        assert!(second.wait().unwrap().success());
        if mode == "admit" {
            assert_eq!(host.status("Ev30").unwrap(), State::Pending);
            assert_eq!(host.list().unwrap(), [("Ev30".into(), State::Pending)]);
            assert!(!host.dir.join("calls").exists());
        }
    }
    assert!(!admit(&host, "U50", "168000.0001").unwrap());
    assert!(admit(&host, "U50", "168000.0000").is_err());
    assert!(worker(&host, "send").wait().unwrap().success());
    assert_eq!(
        host.status("Ev30").unwrap(),
        State::Accepted("123.456".into())
    );
    assert_eq!(fs::read(host.dir.join("calls")).unwrap(), b"!");
    assert_eq!(
        host.list().unwrap(),
        [("Ev30".into(), State::Accepted("123.456".into()))]
    );
    fs::remove_dir_all(&host.dir).unwrap();
}

#[test]
fn interrupted_attempts_never_repost() {
    for (mode, code) in [("before", 71), ("after", 72)] {
        let host = inbox(temp());
        assert!(admit(&host, "U50", "168000.0001").unwrap());
        assert_eq!(worker(&host, mode).wait().unwrap().code(), Some(code));
        assert_eq!(host.status("Ev30").unwrap(), State::Unknown);
        assert_eq!(host.list().unwrap(), [("Ev30".into(), State::Unknown)]);
        assert!(!admit(&host, "U50", "168000.0001").unwrap());
        assert!(worker(&host, "send").wait().unwrap().success());
        let calls = host.dir.join("calls");
        if mode == "before" {
            assert!(!calls.exists())
        } else {
            assert_eq!(fs::read(calls).unwrap(), b"!")
        }
        fs::remove_dir_all(&host.dir).unwrap();
    }
}

#[tokio::test]
async fn reject_drift_damage_and_symlinks_without_dispatch() {
    let mut host = inbox(temp());
    assert!(admit(&host, "U50", "168000.0001").unwrap());
    let path = fs::read_dir(&host.dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let original = fs::read_to_string(&path).unwrap();
    host.sender = "U51".into();
    assert!(host.deliver("Ev30", async |_| panic!()).await.is_err());
    host.sender = "U50".into();
    for damage in [
        original.replace("C40", "C41"),
        format!("{original}attempt"),
        format!("{original}attempted\naccepted 1.2"),
        "X".repeat(1025),
    ] {
        fs::write(&path, &damage).unwrap();
        assert!(host.deliver("Ev30", async |_| panic!()).await.is_err());
        assert!(admit(&host, "U50", "168000.0001").is_err());
        assert!(host.list().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damage);
    }
    let other = host.dir.join("other");
    fs::rename(&path, &other).unwrap();
    fs::write(&other, &original).unwrap();
    std::os::unix::fs::symlink(&other, &path).unwrap();
    assert!(host.deliver("Ev30", async |_| panic!()).await.is_err());
    assert!(host.list().is_err());
    assert_eq!(fs::read_to_string(other).unwrap(), original);
    fs::remove_dir_all(host.dir).unwrap();
}
