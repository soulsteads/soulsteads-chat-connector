use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Call {
    pub(crate) request: String,
    pub(crate) headers: Vec<String>,
    pub(crate) body: Value,
}

pub(crate) fn server(responses: Vec<(u16, &'static str, String)>) -> (String, Receiver<Call>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = channel();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        for (status, extra, body) in responses {
            let mut client = loop {
                match listener.accept() {
                    Ok((client, _)) => break client,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("expected a request: {e}"),
                }
            };
            // Accepted sockets may inherit the listener's nonblocking mode.
            client.set_nonblocking(false).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&client);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut headers = vec![];
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                    length = n.parse().unwrap();
                }
                headers.push(line.into());
            }
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            tx.send(Call {
                request,
                headers,
                body: if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                },
            })
            .unwrap();
            write!(client, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (format!("http://{addr}"), rx)
}
#[tokio::test]
async fn http_throttle_rounds_provider_delays_up_to_whole_seconds() {
    use crate::{Error, http};
    let (url, calls) = server(vec![
        (429, "", r#"{"retry_after":1.25}"#.into()),
        (429, "", r#"{"parameters":{"retry_after":1.25}}"#.into()),
        (429, "", r#"{"parameters":{"retry_after":-1}}"#.into()),
        (429, "", r#"{"retry_after_ms":2100}"#.into()),
        (429, "", r#"{"retry_after":-1}"#.into()),
        (429, "", r#"{"retry_after_ms":0}"#.into()),
    ]);
    let client = http::client(Duration::from_secs(2)).unwrap();
    for delay in [Some(2), Some(2), None, Some(3), None, Some(0)] {
        assert_eq!(
            http::checked(client.get(&url)).await.unwrap_err(),
            Error::RateLimited {
                retry_after_seconds: delay
            }
        );
    }
    assert_eq!(calls.iter().count(), 6);
}
