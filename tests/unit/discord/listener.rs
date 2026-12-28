use super::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message as Frame};

type Peer = WebSocketStream<TcpStream>;

async fn send(socket: &mut Peer, packet: Value) {
    socket
        .send(Frame::Text(packet.to_string().into()))
        .await
        .unwrap();
}

async fn hello(server: &TcpListener) -> (Peer, Value) {
    let mut socket = accept_async(server.accept().await.unwrap().0)
        .await
        .unwrap();
    send(
        &mut socket,
        json!({"op":10,"d":{"heartbeat_interval":15000}}),
    )
    .await;
    let frame = socket.next().await.unwrap().unwrap();
    let open = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    (socket, open)
}

fn ready() -> Value {
    json!({"op":0,"s":1,"t":"READY","d":{
        "user":{"id":"100"},"session_id":"fixture-session",
        "resume_gateway_url":"wss://gateway.discord.gg"
    }})
}

fn message(sequence: u64, id: &str) -> Value {
    json!({"op":0,"s":sequence,"t":"MESSAGE_CREATE",
           "d":{"id":id,"type":0,"channel_id":"300","content":"ping","author":{"id":"200","bot":false}}})
}

async fn listen<'a>(discord: &'a Discord, endpoint: &'a str) -> Listener<'a> {
    let scope = Scope::DirectMessages;
    let gateway = discord.connect_to(endpoint, scope).await.unwrap();
    let mut listener = Listener::new(discord, scope, gateway);
    listener.fixture = Some(endpoint);
    listener
}

// Matrix and HTTP can compile in different Rustls backends. A Discord dial
// in a fresh process must start TLS without relying on Matrix to run first.
#[cfg(all(feature = "matrix-native", unix))]
#[tokio::test]
async fn discord_gateway_starts_tls_alongside_native_matrix() {
    use tokio::io::AsyncReadExt;

    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("wss://{}/?v=10&encoding=json", peer.local_addr().unwrap());
    let discord = Discord::new("fixture.bot.token", "100").unwrap();
    let server = async {
        let (mut stream, _) = peer.accept().await.unwrap();
        let mut header = [0; 5];
        stream.read_exact(&mut header).await.unwrap();
        assert_eq!(&header[..2], &[0x16, 0x03], "expected TLS handshake");
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(discord.connect_to(&endpoint, Scope::DirectMessages), server)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(Error::Transport)));
}

async fn message_id(listener: &mut Listener<'_>) -> String {
    match listener.next_event().await.unwrap() {
        ListenerEvent::Message(message) => message.event_id().to_owned(),
        ListenerEvent::Gap { .. } => panic!("expected message"),
    }
}

#[tokio::test]
async fn resumes_behind_one_listener_and_requires_opt_in_after_gap() {
    tokio::time::timeout(Duration::from_secs(6), async {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", server.local_addr().unwrap());
        let (fresh_allowed, allow_fresh) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let (mut initial, identify) = hello(&server).await;
            assert_eq!(identify["op"], 2);
            send(&mut initial, ready()).await;
            send(&mut initial, message(2, "400")).await;
            send(&mut initial, json!({"op":7})).await;

            let (mut replay, resume) = hello(&server).await;
            assert_eq!(resume["op"], 6);
            assert_eq!(resume["d"]["seq"], 2);
            send(&mut replay, message(3, "401")).await;
            send(&mut replay, json!({"op":0,"s":4,"t":"RESUMED","d":{}})).await;
            send(&mut replay, message(5, "402")).await;
            send(&mut replay, json!({"op":7})).await;

            let (mut expired, resume) = hello(&server).await;
            assert_eq!(resume["op"], 6);
            assert_eq!(resume["d"]["seq"], 5);
            send(&mut expired, json!({"op":9,"d":false})).await;
            allow_fresh.await.unwrap();

            let (mut fresh, identify) = hello(&server).await;
            assert_eq!(identify["op"], 2);
            send(&mut fresh, ready()).await;
            send(&mut fresh, message(2, "403")).await;
        });
        let discord = Discord::new("fixture.bot.token", "100").unwrap();
        let mut listener = listen(&discord, &endpoint).await;
        assert!(matches!(
            listener.start_new_session().await,
            Err(ListenerError::NotInGap)
        ));
        for id in ["400", "401", "402"] {
            assert_eq!(message_id(&mut listener).await, id);
        }
        assert!(matches!(
            listener.next_event().await.unwrap(),
            ListenerEvent::Gap {
                reason: GapReason::SessionUnavailable,
                error: Error::GatewayClosed(None),
            }
        ));
        assert!(matches!(
            listener.next_event().await,
            Err(ListenerError::GapRequiresNewSession)
        ));
        fresh_allowed.send(()).unwrap();
        listener.start_new_session().await.unwrap();
        assert_eq!(message_id(&mut listener).await, "403");
        peer.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_websocket_handshake_does_not_reset_the_resume_budget() {
    tokio::time::timeout(Duration::from_secs(6), async {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", server.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (mut initial, _) = hello(&server).await;
            send(&mut initial, ready()).await;
            send(&mut initial, json!({"op":7})).await;
            for _ in 0..MAX_RESUME_ATTEMPTS {
                let (mut socket, resume) = hello(&server).await;
                assert_eq!(resume["op"], 6);
                assert_eq!(resume["d"]["seq"], 1);
                send(&mut socket, json!({"op":7})).await;
            }
            // An unexpected fifth resume would be visible as a new TCP connection.
            assert!(
                tokio::time::timeout(Duration::from_millis(200), server.accept())
                    .await
                    .is_err()
            );
        });
        let discord = Discord::new("fixture.bot.token", "100").unwrap();
        let mut listener = listen(&discord, &endpoint).await;
        assert!(matches!(
            listener.next_event().await.unwrap(),
            ListenerEvent::Gap {
                reason: GapReason::ResumeAttemptsExhausted,
                error: Error::GatewayClosed(None),
            }
        ));
        assert!(matches!(
            listener.next_event().await,
            Err(ListenerError::GapRequiresNewSession)
        ));
        peer.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn auth_failure_is_terminal_without_resume() {
    tokio::time::timeout(Duration::from_secs(6), async {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", server.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (mut socket, _) = hello(&server).await;
            let mut event = ready();
            event["d"]["user"]["id"] = json!("999");
            send(&mut socket, event).await;
            assert!(
                tokio::time::timeout(Duration::from_millis(200), server.accept())
                    .await
                    .is_err()
            );
        });
        let discord = Discord::new("fixture.bot.token", "100").unwrap();
        let mut listener = listen(&discord, &endpoint).await;
        assert!(matches!(
            listener.next_event().await,
            Err(ListenerError::Gateway(Error::Authentication))
        ));
        assert!(matches!(
            listener.next_event().await,
            Err(ListenerError::Stopped)
        ));
        peer.await.unwrap();
    })
    .await
    .unwrap();
}
