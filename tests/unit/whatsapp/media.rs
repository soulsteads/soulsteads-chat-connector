use super::*;
use crate::Provider;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode},
    response::Response,
};
use hmac::Mac;
use std::sync::{Arc, Mutex};

const PNG_FIXTURE: &[u8] = b"\x89PNG\r\n\x1a\nfixture-image-bytes";
const TEXT_FIXTURE: &[u8] = b"ordinary file\n";

fn event(kind: &str, id: &str, media: Value) -> Value {
    let mut value = json!({"id":id,"from":"15125550100","type":kind});
    value[kind] = media;
    value
}

fn signed_ingress(connector: &WhatsApp, events: Vec<Value>) -> Vec<Message> {
    let body = serde_json::to_vec(&json!({
        "object":"whatsapp_business_account",
        "entry":[{"id":"1234","changes":[{"field":"messages","value":{
            "messaging_product":"whatsapp",
            "metadata":{"phone_number_id":"5678"},
            "messages":events
        }}]}]
    }))
    .unwrap();
    let mut hmac = super::super::verifier("app-secret");
    hmac.update(&body);
    connector
        .events(&format!("sha256={:x}", hmac.finalize().into_bytes()), &body)
        .unwrap()
}

type Calls = Arc<Mutex<Vec<(Method, String, Vec<u8>)>>>;

async fn fixture() -> (WhatsApp, Calls, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let calls = Calls::default();
    let router = Router::new()
        .fallback(serve)
        .with_state((base.clone(), calls.clone()));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut connector =
        WhatsApp::new("access-fixture", "app-secret", "verify-me", "1234", "5678").unwrap();
    connector.origin = base;
    (connector, calls, task)
}

async fn serve(State((base, calls)): State<(String, Calls)>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    assert_eq!(parts.headers[AUTHORIZATION], "Bearer access-fixture");
    let body = to_bytes(body, MAX_ATTACHMENT_BYTES + 4096).await.unwrap();
    let target = parts.uri.to_string();
    calls
        .lock()
        .unwrap()
        .push((parts.method.clone(), target.clone(), body.to_vec()));
    let response = match (parts.method, target.as_str()) {
        (Method::GET, "/100?phone_number_id=5678") => {
            json!({"id":"100","file_size":PNG_FIXTURE.len(),"url":format!("{base}/photo")})
                .to_string()
        }
        (Method::GET, "/200?phone_number_id=5678") => {
            json!({"id":"200","file_size":TEXT_FIXTURE.len(),"url":format!("{base}/ordinary")})
                .to_string()
        }
        (Method::GET, "/300?phone_number_id=5678") => {
            json!({"id":"300","file_size":MAX_ATTACHMENT_BYTES + 1,"url":format!("{base}/unused")})
                .to_string()
        }
        (Method::GET, "/photo") => return Response::new(Body::from(PNG_FIXTURE)),
        (Method::GET, "/ordinary") => return Response::new(Body::from(TEXT_FIXTURE)),
        (Method::POST, "/5678/media") => {
            assert!(
                parts.headers["content-type"]
                    .to_str()
                    .unwrap()
                    .starts_with("multipart/form-data; boundary=")
            );
            assert!(
                body.windows(b"name=\"messaging_product\"".len())
                    .any(|window| window == b"name=\"messaging_product\"")
            );
            json!({"id":"400"}).to_string()
        }
        (Method::POST, "/5678/messages") => json!({"messages":[{"id":"wamid.sent"}]}).to_string(),
        _ => {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::empty())
                .unwrap();
        }
    };
    Response::new(Body::from(response))
}

#[tokio::test]
async fn signed_photo_and_document_round_trip_preserve_media_and_original_reply() {
    let (connector, calls, task) = fixture().await;
    let messages = signed_ingress(
        &connector,
        vec![
            event(
                "image",
                "wamid.image",
                json!({"id":"100","mime_type":"image/png"}),
            ),
            event(
                "document",
                "wamid.doc",
                json!({"id":"200","filename":"notes.txt","caption":"Here"}),
            ),
        ],
    );
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].provider(), Provider::WhatsApp);
    assert_eq!(messages[0].text(), "");
    assert_eq!(messages[1].text(), "Here");
    assert!(
        calls.lock().unwrap().is_empty(),
        "ingress must not download"
    );
    let chat: &dyn AttachmentChat = &connector;
    let image = chat
        .receive_attachment(&messages[0])
        .await
        .unwrap()
        .unwrap();
    let document = chat
        .receive_attachment(&messages[1])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (image.filename(), image.bytes()),
        ("image.png", PNG_FIXTURE)
    );
    assert_eq!(
        (document.filename(), document.bytes()),
        ("notes.txt", TEXT_FIXTURE)
    );
    assert_eq!(
        chat.reply_with_attachment(&messages[0], "", &image)
            .await
            .unwrap()
            .message_id,
        "wamid.sent"
    );
    assert_eq!(
        chat.reply_with_attachment(&messages[1], "Ack", &document)
            .await
            .unwrap()
            .message_id,
        "wamid.sent"
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 8);
    for (index, wire, mime) in [
        (4, PNG_FIXTURE, b"image/png".as_slice()),
        (6, TEXT_FIXTURE, b"text/plain".as_slice()),
    ] {
        assert_eq!(calls[index].1, "/5678/media");
        assert!(
            calls[index]
                .2
                .windows(wire.len())
                .any(|window| window == wire)
        );
        assert!(
            calls[index]
                .2
                .windows(mime.len())
                .any(|window| window == mime)
        );
    }
    let photo: Value = serde_json::from_slice(&calls[5].2).unwrap();
    let document: Value = serde_json::from_slice(&calls[7].2).unwrap();
    assert_eq!(
        photo,
        json!({
            "messaging_product":"whatsapp","recipient_type":"individual","to":"15125550100",
            "type":"image","image":{"id":"400"},"context":{"message_id":"wamid.image"}
        })
    );
    assert_eq!(
        document,
        json!({
            "messaging_product":"whatsapp","recipient_type":"individual","to":"15125550100",
            "type":"document","document":{"id":"400","filename":"notes.txt","caption":"Ack"},
            "context":{"message_id":"wamid.doc"}
        })
    );
    task.abort();
}

#[tokio::test]
async fn unsupported_upload_and_oversized_download_do_not_send_or_fetch_media() {
    let (connector, calls, task) = fixture().await;
    let messages = signed_ingress(
        &connector,
        vec![event(
            "document",
            "wamid.large",
            json!({"id":"300","filename":"report.pdf"}),
        )],
    );
    let unknown = Attachment::new("report.zip", vec![1, 2, 3]).unwrap();
    assert!(matches!(
        connector
            .reply_with_attachment(&messages[0], "", &unknown)
            .await,
        Err(Error::Unsupported)
    ));
    let other = WhatsApp::new("access-fixture", "app-secret", "verify-me", "1234", "9999").unwrap();
    assert!(matches!(
        other.receive_attachment(&messages[0]).await,
        Err(Error::WrongDestination)
    ));
    assert!(calls.lock().unwrap().is_empty());
    assert!(matches!(
        connector.receive_attachment(&messages[0]).await,
        Err(Error::AttachmentLimit)
    ));
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "/300?phone_number_id=5678");
    task.abort();
}
