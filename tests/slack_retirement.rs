//! Bounded local Slack transport retirement. These fixtures never contact Slack.
#![cfg(feature = "slack-socket-mode")]
use axum::{
    Json, Router,
    http::HeaderMap,
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use soulsteads_chat_connector::slack::{
    SlackHostFrame, SlackHostRetireRefusal, SlackHostRetirement, SlackHostSocket, SlackWebApi,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

struct Fixture {
    origin: String,
    opens: Arc<AtomicUsize>,
    server: JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn fixture() -> (Fixture, TcpListener) {
    let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/link/?ticket=fixture", ws.local_addr().unwrap());
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", http.local_addr().unwrap());
    let opens = Arc::new(AtomicUsize::new(0));
    let counter = opens.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            http,
            Router::new()
                .route(
                    "/api/auth.test",
                    post(|headers: HeaderMap| async move {
                        assert_eq!(headers["authorization"], "Bearer bot-fixture");
                        Json(json!({"ok":true,"user_id":"UBOT","team_id":"TTEAM","bot_id":"BBOT"}))
                    }),
                )
                .route(
                    "/api/bots.info",
                    get(|| async { Json(json!({"ok":true,"bot":{"id":"BBOT","app_id":"AAPP"}})) }),
                )
                .route(
                    "/api/apps.connections.open",
                    post(move |headers: HeaderMap| {
                        let url = url.clone();
                        let counter = counter.clone();
                        async move {
                            assert_eq!(headers["authorization"], "Bearer app-fixture");
                            counter.fetch_add(1, Ordering::SeqCst);
                            Json(json!({"ok":true,"url":url}))
                        }
                    }),
                ),
        )
        .await
        .unwrap();
    });
    (
        Fixture {
            origin,
            opens,
            server,
        },
        ws,
    )
}

async fn connect(f: &Fixture) -> SlackHostSocket {
    let api = SlackWebApi::new(&f.origin, "bot-fixture").unwrap();
    let identity = api.identify(true).await.unwrap();
    api.connect_host_socket("app-fixture", &identity)
        .await
        .unwrap()
}

fn hello() -> Message {
    Message::Text(
        json!({"type":"hello","connection_info":{"app_id":"AAPP"}})
            .to_string()
            .into(),
    )
}

fn delivery() -> Message {
    Message::Text(json!({"type":"events_api","envelope_id":"fixture-delivery","payload":{
        "type":"event_callback","team_id":"TTEAM","api_app_id":"AAPP",
        "event":{"type":"app_mention","channel":"CROOM","user":"UOWNER","ts":"42.000001","text":"<@UBOT> fixture"}
    }}).to_string().into())
}

fn refused(outcome: SlackHostRetirement, expected: SlackHostRetireRefusal) -> SlackHostSocket {
    match outcome {
        SlackHostRetirement::Refused { socket, reason } => {
            assert_eq!(reason, expected);
            *socket
        }
        _ => panic!("retirement must refuse before touching the socket"),
    }
}

#[tokio::test]
async fn retirement_preserves_refused_socket_and_only_accepts_normal_peer_close() {
    timeout(Duration::from_secs(8), async {
        let (f, ws) = fixture().await;
        let peer = tokio::spawn(async move {
            let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            wire.send(hello()).await.unwrap();
            wire.send(delivery()).await.unwrap();
            let ack = wire.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(ack.to_text().unwrap()).unwrap(),
                json!({"envelope_id":"fixture-delivery"})
            );
            assert!(matches!(
                wire.next().await.unwrap().unwrap(),
                Message::Close(_)
            ));
            // Tungstenite normally queues the corresponding close reply on read.
            wire.flush().await.unwrap();
        });
        let socket = connect(&f).await;
        let mut socket = refused(socket.retire().await, SlackHostRetireRefusal::Unverified);
        assert!(matches!(
            socket.next().await.unwrap(),
            SlackHostFrame::Hello
        ));
        let SlackHostFrame::Delivery(handle) = socket.next().await.unwrap() else {
            panic!("missing owned delivery");
        };
        let mut socket = refused(
            socket.retire().await,
            SlackHostRetireRefusal::OutstandingDelivery,
        );
        socket.acknowledge(handle, None).await.unwrap();
        assert!(matches!(
            socket.retire().await,
            SlackHostRetirement::Retired(_)
        ));
        peer.await.unwrap();
        assert_eq!(f.opens.load(Ordering::SeqCst), 1);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retirement_does_not_ack_dropped_unadmitted_delivery() {
    timeout(Duration::from_secs(8), async {
        let (f, ws) = fixture().await;
        let peer = tokio::spawn(async move {
            let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            wire.send(hello()).await.unwrap();
            wire.send(delivery()).await.unwrap();
            // A host may deliberately leave an unadmitted event unacknowledged.
            // No application receipt may be manufactured during retirement.
            assert!(matches!(
                wire.next().await.unwrap().unwrap(),
                Message::Close(_)
            ));
            wire.flush().await.unwrap();
        });
        let mut socket = connect(&f).await;
        assert!(matches!(
            socket.next().await.unwrap(),
            SlackHostFrame::Hello
        ));
        let SlackHostFrame::Delivery(handle) = socket.next().await.unwrap() else {
            panic!("missing owned delivery");
        };
        drop(handle);
        assert!(matches!(
            socket.retire().await,
            SlackHostRetirement::Retired(_)
        ));
        peer.await.unwrap();
        assert_eq!(f.opens.load(Ordering::SeqCst), 1);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retirement_without_peer_close_or_with_pending_frame_is_unconfirmed() {
    timeout(Duration::from_secs(10), async {
        for queued_frame in [false, true] {
            let (f, ws) = fixture().await;
            let peer = tokio::spawn(async move {
                let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
                wire.send(hello()).await.unwrap();
                if queued_frame {
                    wire.send(delivery()).await.unwrap();
                }
                assert!(matches!(
                    wire.next().await.unwrap().unwrap(),
                    Message::Close(_)
                ));
                // Drop without flushing a peer close. The host must not claim
                // retirement on a transport error or queued application data.
            });
            let mut socket = connect(&f).await;
            assert!(matches!(
                socket.next().await.unwrap(),
                SlackHostFrame::Hello
            ));
            assert!(matches!(
                socket.retire().await,
                SlackHostRetirement::Unconfirmed
            ));
            peer.await.unwrap();
            assert_eq!(f.opens.load(Ordering::SeqCst), 1);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retirement_timeout_and_cancel_never_produce_receipt_or_open_replacement() {
    timeout(Duration::from_secs(10), async {
        for cancel in [false, true] {
            let (f, ws) = fixture().await;
            let observed = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let observed_peer = observed.clone();
            let release_peer = release.clone();
            let peer = tokio::spawn(async move {
                let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
                wire.send(hello()).await.unwrap();
                assert!(matches!(
                    wire.next().await.unwrap().unwrap(),
                    Message::Close(_)
                ));
                observed_peer.notify_one();
                release_peer.notified().await;
            });
            let mut socket = connect(&f).await;
            assert!(matches!(
                socket.next().await.unwrap(),
                SlackHostFrame::Hello
            ));
            let retire = tokio::spawn(socket.retire());
            observed.notified().await;
            if cancel {
                retire.abort();
                assert!(retire.await.err().is_some_and(|err| err.is_cancelled()));
            } else {
                assert!(matches!(
                    retire.await.unwrap(),
                    SlackHostRetirement::Unconfirmed
                ));
            }
            release.notify_one();
            peer.await.unwrap();
            assert_eq!(f.opens.load(Ordering::SeqCst), 1);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retirement_refuses_a_socket_rejected_by_wrong_app_hello() {
    timeout(Duration::from_secs(8), async {
        let (f, ws) = fixture().await;
        let peer = tokio::spawn(async move {
            let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
            wire.send(Message::Text(
                json!({"type":"hello","connection_info":{"app_id":"AOTHER"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            // An unusable-socket refusal must not manufacture a close request.
            assert!(!matches!(wire.next().await, Some(Ok(Message::Close(_)))));
        });
        let mut socket = connect(&f).await;
        let Err(error) = socket.next().await else {
            panic!("wrong app accepted");
        };
        assert!(error.is_terminal_credential_error());
        let mut socket = refused(socket.retire().await, SlackHostRetireRefusal::Unusable);
        assert!(socket.next().await.is_err());
        drop(socket);
        peer.await.unwrap();
        assert_eq!(f.opens.load(Ordering::SeqCst), 1);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retirement_rejects_abnormal_peer_close() {
    use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};
    timeout(Duration::from_secs(8), async {
        for code in [CloseCode::Normal, CloseCode::Error] {
            let (f, ws) = fixture().await;
            let peer = tokio::spawn(async move {
                let mut wire = accept_async(ws.accept().await.unwrap().0).await.unwrap();
                wire.send(hello()).await.unwrap();
                wire.send(Message::Close(Some(CloseFrame {
                    code,
                    reason: "".into(),
                })))
                .await
                .unwrap();
                let _ = wire.next().await;
            });
            let mut socket = connect(&f).await;
            assert!(matches!(
                socket.next().await.unwrap(),
                SlackHostFrame::Hello
            ));
            let outcome = socket.retire().await;
            if code == CloseCode::Normal {
                assert!(matches!(outcome, SlackHostRetirement::Retired(_)));
            } else {
                assert!(matches!(outcome, SlackHostRetirement::Unconfirmed));
            }
            peer.await.unwrap();
            assert_eq!(f.opens.load(Ordering::SeqCst), 1);
        }
    })
    .await
    .unwrap();
}
