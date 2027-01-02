use super::bench::{Bench, Report, Scenario};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use soulsteads_chat_connector::{
    Attachment, Error, MAX_ATTACHMENT_BYTES,
    web::{Snapshot, WebChat},
};
use std::fmt::Write as _;
use std::net::SocketAddr;

#[derive(Clone)]
struct Guard {
    authority: String,
    origin: String,
}

// Test-only harness around the public provider API. Not a deployment entry point.
pub(super) fn loopback_router(
    chat: &WebChat,
    bound: SocketAddr,
    bench: Bench,
) -> Result<Router, Error> {
    if !bound.ip().is_loopback() || bound.port() == 0 {
        return Err(Error::Configuration);
    }
    let authority = bound.to_string();
    let guard = Guard {
        origin: format!("http://{authority}"),
        authority,
    };
    Ok(Router::new()
        .route("/", get(index))
        .route("/app.js", get(script))
        .route("/style.css", get(style))
        .route(
            "/api/messages",
            post(submit).layer(DefaultBodyLimit::max(25 * 1024)),
        )
        .route(
            "/api/uploads",
            post(upload).layer(DefaultBodyLimit::max(MAX_ATTACHMENT_BYTES + 25 * 1024)),
        )
        .route("/api/attachments/{row_id}", get(download))
        .route("/api/events", get(events))
        .route("/api/scenario", get(scenario_report).post(start_scenario))
        .layer(Extension(bench))
        .with_state(chat.clone())
        .layer(middleware::from_fn_with_state(guard, guard_request)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioInput {
    scenario: Scenario,
}

async fn scenario_report(
    Extension(bench): Extension<Bench>,
) -> Result<Json<Option<Report>>, StatusCode> {
    bench
        .latest()
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn start_scenario(
    State(chat): State<WebChat>,
    Extension(bench): Extension<Bench>,
    Json(input): Json<ScenarioInput>,
) -> Response {
    submit_result(bench.start(&chat, input.scenario))
}

fn exactly_one(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let all = headers.get_all(name);
    let mut entries = all.iter();
    let value = entries.next()?.to_str().ok()?;
    entries.next().is_none().then_some(value)
}

async fn guard_request(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    // The demo is deliberately bound to the exact numerical loopback
    // authority. Reject arbitrary Host values instead of trusting DNS.
    let host_matches = exactly_one(headers, header::HOST) == Some(guard.authority.as_str());
    let write = request.method() != Method::GET && request.method() != Method::HEAD;
    let origin_allowed = if write || headers.contains_key(header::ORIGIN) {
        exactly_one(headers, header::ORIGIN) == Some(guard.origin.as_str())
    } else {
        true
    };
    let mut response = if host_matches && origin_allowed {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self';              form-action 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn index() -> Html<&'static str> {
    Html(include_str!("index.html"))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("app.js"),
    )
}

async fn style() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("style.css"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    text: String,
}

#[derive(Serialize)]
struct Accepted {
    message_id: String,
}

async fn submit(State(chat): State<WebChat>, Json(input): Json<Input>) -> Response {
    submit_result(chat.submit("local-owner", &input.text))
}

async fn upload(State(chat): State<WebChat>, multipart: Multipart) -> Response {
    match tokio::time::timeout(std::time::Duration::from_secs(10), read_upload(multipart)).await {
        Ok(Ok((text, file))) => {
            submit_result(chat.submit_with_attachment("local-owner", &text, file))
        }
        Ok(Err(status)) => status.into_response(),
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

async fn read_upload(mut multipart: Multipart) -> Result<(String, Attachment), StatusCode> {
    let mut text = None;
    let mut file = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| error.status())?
    {
        match field.name() {
            Some("text") if text.is_none() && field.file_name().is_none() => {
                let bytes = field.bytes().await.map_err(|error| error.status())?;
                if bytes.len() > 4096 * 4 {
                    return Err(StatusCode::UNPROCESSABLE_ENTITY);
                }
                // FormData expands textarea newlines to CRLF. Count the same
                // text the user entered, just as the JSON message route does.
                let caption = std::str::from_utf8(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
                text = Some(caption.replace("\r\n", "\n"));
            }
            Some("file") if file.is_none() => {
                let filename = field.file_name().ok_or(StatusCode::BAD_REQUEST)?.to_owned();
                let bytes = field.bytes().await.map_err(|error| error.status())?;
                if bytes.len() > MAX_ATTACHMENT_BYTES {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                file = Some(
                    Attachment::new(filename, bytes.to_vec())
                        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?,
                );
            }
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok((
        text.unwrap_or_default(),
        file.ok_or(StatusCode::BAD_REQUEST)?,
    ))
}

async fn download(State(chat): State<WebChat>, Path(row_id): Path<u64>) -> Response {
    let file = match chat.retained_attachment(row_id) {
        Ok(Some(file)) => file,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    // Always download as uninterpreted bytes. Encode the original label in
    // RFC 5987 syntax rather than interpolating it into a quoted header.
    let mut disposition = String::from("attachment; filename=\"download\"; filename*=UTF-8''");
    for byte in file.filename().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            disposition.push(char::from(byte));
        } else {
            let _ = write!(disposition, "%{byte:02X}");
        }
    }
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, disposition.as_str()),
        ],
        file.bytes().to_vec(),
    )
        .into_response()
}

fn submit_result(result: Result<String, Error>) -> Response {
    match result {
        Ok(message_id) => (StatusCode::ACCEPTED, Json(Accepted { message_id })).into_response(),
        Err(Error::TextLimit) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "Enter 1–4096 characters.").into_response()
        }
        Err(Error::GatewayBackpressure | Error::Transport) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Chat is busy or unavailable. Nothing was queued.",
        )
            .into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    #[serde(default)]
    after: u64,
}

async fn events(
    State(chat): State<WebChat>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Snapshot>, StatusCode> {
    chat.snapshot_after(cursor.after)
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulsteads_chat_connector::{
        AttachmentChat, Chat, TypingOutcome,
        format::{ToolPreview, ToolStatus},
    };
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::timeout,
    };

    async fn request(addr: std::net::SocketAddr, raw: &str) -> String {
        timeout(Duration::from_secs(5), async {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            stream.write_all(raw.as_bytes()).await.unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await.unwrap();
            String::from_utf8(bytes).unwrap()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn loopback_browser_signals_keep_tool_and_reply_content_safe() {
        let (chat, mut inbox) = WebChat::new("browser-fixture").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(loopback_router(&chat, "0.0.0.0:8789".parse().unwrap(), Bench::default()).is_err());
        let app = loopback_router(&chat, addr, Bench::default()).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let root = request(
            addr,
            &format!("GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(root.starts_with("HTTP/1.1 200"), "{root}");
        assert!(root.contains("content-security-policy: default-src 'none'"));
        assert!(root.contains("cache-control: no-store"));
        assert!(root.contains("src=\"/app.js\""));
        let app_js = request(
            addr,
            &format!("GET /app.js HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(app_js.contains("text/javascript"));
        let wrong_host = request(
            addr,
            "GET / HTTP/1.1\r\nHost: other.invalid\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(wrong_host.starts_with("HTTP/1.1 403"), "{wrong_host}");

        let body = r#"{"text":"<script>not markup</script>"}"#;
        let post = |origin: &str| {
            format!(
                "POST /api/messages HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let cross_origin = request(addr, &post("https://other.invalid")).await;
        assert!(cross_origin.starts_with("HTTP/1.1 403"));
        assert!(inbox.try_recv().is_err());
        let accepted = request(addr, &post(&format!("http://{addr}"))).await;
        assert!(accepted.starts_with("HTTP/1.1 202"), "{accepted}");
        let event = inbox.recv().await.unwrap();
        assert_eq!(event.sender_id(), "local-owner");
        assert_eq!(event.text(), "<script>not markup</script>");
        assert!(
            chat.snapshot_after(0).unwrap().messages[0]
                .formatted_html
                .is_none()
        );

        assert_eq!(chat.indicate_typing(&event).await, Ok(TypingOutcome::Sent));
        let typing = request(
            addr,
            &format!(
                "GET /api/events?after=1 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert!(typing.contains("\"typing\":true"), "{typing}");
        chat.show_tool(
            &event,
            "exec_command",
            ToolStatus::Completed,
            ToolPreview {
                command: Some("cargo test --locked"),
                ..ToolPreview::default()
            },
        )
        .await
        .unwrap();
        chat.respond(&event, "**Pong** with <span>literal markup</span>.")
            .await
            .unwrap();
        let output = chat.snapshot_after(1).unwrap();
        assert_eq!(output.messages.len(), 2);
        assert!(!output.typing);
        assert_eq!(
            output.messages[0].in_reply_to.as_deref(),
            Some(event.event_id())
        );
        assert!(output.messages[0].text.contains("cargo test --locked"));
        assert!(!output.messages[0].text.contains("Output"));
        let html = output.messages[1].formatted_html.as_deref().unwrap();
        assert!(html.contains("<b>Pong</b>"), "{html}");
        assert!(
            html.contains("&lt;span&gt;") && !html.contains("<span>"),
            "{html}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn multipart_upload_and_download_keep_binary_bytes_off_the_transcript() {
        let (chat, mut inbox) = WebChat::new("room").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = loopback_router(&chat, addr, Bench::default()).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let boundary = "fixture-boundary";
        let prefix = "a".repeat(4090);
        let encoded = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\n{prefix}\r\nabcde\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"report & notes.bin\"\r\nContent-Type: application/octet-stream\r\n\r\nfixture bytes\r\n--{boundary}--\r\n"
        );
        let submitted = request(
        addr,
        &format!(
            "POST /api/uploads HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\n\r\n{encoded}",
            encoded.len()
        ),
    )
    .await;
        assert!(submitted.starts_with("HTTP/1.1 202"), "{submitted}");
        let event = inbox.recv().await.unwrap();
        assert_eq!(event.text(), format!("{prefix}\nabcde"));
        assert_eq!(
            chat.receive_attachment(&event)
                .await
                .unwrap()
                .unwrap()
                .bytes(),
            b"fixture bytes"
        );
        let received = request(
            addr,
            &format!(
                "GET /api/attachments/{} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n",
                event.event_id()
            ),
        )
        .await;
        assert!(received.starts_with("HTTP/1.1 200"), "{received}");
        assert!(received.contains("content-type: application/octet-stream"));
        assert!(received.contains("filename*=UTF-8''report%20%26%20notes.bin"));
        assert!(received.ends_with("\r\n\r\nfixture bytes"));
        let snapshot = request(
            addr,
            &format!("GET /api/events HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(snapshot.contains("report & notes.bin"));
        assert!(!snapshot.contains("fixture bytes"));
        server.abort();
    }
}
