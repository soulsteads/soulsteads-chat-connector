use super::*;
use axum::{Json, Router, body::Body, extract::Request, response::Response};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn telegram_links_map_the_documented_numeric_ranges() {
    let resolve = |channel| {
        ChatReference::parse(
            Provider::Telegram,
            &format!("https://t.me/c/{channel}/123"),
            None,
        )
    };
    for (channel, expected) in [
        ("1", "-1000000000001"),
        ("1234567890", "-1001234567890"),
        ("12345678901", "-1012345678901"),
        ("997852516352", "-1997852516352"),
        ("1002147483649", "-2002147483649"),
        ("3000000000000", "-4000000000000"),
    ] {
        assert_eq!(resolve(channel).unwrap().exact_id(), Some(expected));
        assert!(valid_chat_id(Provider::Telegram, expected));
    }
    for invalid in [
        "0",
        "-1",
        "0123",
        "997852516353",
        "1002147483648",
        "3000000000001",
        "9223372036854775808",
    ] {
        assert_eq!(
            resolve(invalid).err(),
            Some(SelectionError::InvalidReference)
        );
    }
    for invalid in [
        "-9223372036854775808",
        "-4000000000001",
        "-2002147483648",
        "-1000000000000",
        "1099511627776",
    ] {
        assert!(!valid_chat_id(Provider::Telegram, invalid));
    }
}

#[tokio::test]
async fn local_references_and_ambiguous_invitations_never_contact_a_provider() {
    let exact = [
        (
            Provider::Telegram,
            "https://t.me/c/23456789/11/21?single",
            "-1000023456789",
        ),
        (
            Provider::Telegram,
            "tg://privatepost?channel=23456789&post=123",
            "-1000023456789",
        ),
        (Provider::Telegram, "-1000023456789", "-1000023456789"),
        (Provider::Discord, "123456", "123456"),
        (Provider::Slack, "C01234567", "C01234567"),
        (
            Provider::Mattermost,
            "a1234567890123456789012345",
            "a1234567890123456789012345",
        ),
        (
            Provider::Matrix,
            "https://matrix.to/#/%21abc%3Aexample.org/$event?via=another.example",
            "!abc:example.org",
        ),
        (
            Provider::Matrix,
            "https://app.element.io/#/room/!room:matrix.example",
            "!room:matrix.example",
        ),
        (
            Provider::Matrix,
            "matrix:roomid/abc:example.org?via=example.net",
            "!abc:example.org",
        ),
        (
            Provider::WhatsApp,
            "https://wa.me/15550101234?text=never-send-this",
            "15550101234@s.whatsapp.net",
        ),
        (
            Provider::WhatsApp,
            "whatsapp://send?phone=15550101234",
            "15550101234@s.whatsapp.net",
        ),
        (Provider::WhatsApp, "123456789@lid", "123456789@lid"),
    ];
    for (provider, link, id) in exact {
        let reference = ChatReference::parse(provider, link, None).unwrap();
        assert_eq!(reference.exact_id(), Some(id));
        assert_eq!(reference.resolve(None).await.as_deref(), Ok(id));
    }
    for (provider, link, server) in [
        (Provider::Telegram, "https://t.me/+hidden-fixture", None),
        (Provider::Telegram, "tg://join?invite=fixture", None),
        (
            Provider::Slack,
            "https://join.slack.com/t/example/shared_invite/fixture",
            None,
        ),
        (
            Provider::Mattermost,
            "https://chat.example/join/fixture",
            Some("https://chat.example"),
        ),
    ] {
        assert_eq!(
            ChatReference::parse(provider, link, server).err(),
            Some(SelectionError::AmbiguousInvitation)
        );
    }
    assert_eq!(
        ChatReference::parse(
            Provider::WhatsApp,
            "https://chat.whatsapp.com/fixture",
            None
        )
        .unwrap()
        .resolve(None)
        .await,
        Err(SelectionError::LinkedDeviceRequired),
    );
    for (provider, link) in [
        (
            Provider::Telegram,
            "https://t.me@host.invalid/c/23456789/10",
        ),
        (Provider::Telegram, "https://t.me/c/9999999999999999999/10"),
        (
            Provider::Slack,
            "https://example.slack.com.evil.test/archives/C0123",
        ),
        (Provider::Discord, "https://discord.com/channels/@me/123"),
        (Provider::Discord, "https://discord.gg/not%2Fone"),
        (Provider::Matrix, "https://matrix.to/#/%21team%2Fescape"),
        (
            Provider::WhatsApp,
            "https://api.whatsapp.com/send?phone=1555&phone=1666",
        ),
    ] {
        assert_eq!(
            ChatReference::parse(provider, link, None).err(),
            Some(SelectionError::InvalidReference)
        );
    }
}

#[tokio::test]
async fn authenticated_lookups_use_only_fixed_read_paths_and_require_one_matching_room() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let app = Router::new().fallback(move |request: Request| {
        let calls = seen.clone();
        async move {
            let (parts, body) = request.into_parts();
            let headers = parts.headers;
            let path = parts.uri.path_and_query().unwrap().as_str();
            let auth = headers.get("authorization").and_then(|value| value.to_str().ok());
            calls.lock().unwrap().push((parts.method.to_string(), path.to_owned()));
            let room = match (parts.method.as_str(), path, auth) {
                ("POST", "/bot1:fixture/getChat", None) => {
                    let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
                    let body = serde_json::from_slice::<Value>(&bytes).unwrap();
                    assert!(matches!(body["chat_id"].as_str(), Some("@public_chat" | "@alternate" | "@unrelated")));
                    json!({"ok": true, "result":{"id":-1000000001234_i64,"type":"supergroup",
                        "username":"PUBLIC_CHAT","active_usernames":["ALTERNATE"]}})
                }
                ("POST", "/api/auth.test", Some("Bearer fixture")) => {
                    json!({"ok":true,"team_id":"T1234","user_id":"U1234","url":"https://ops.slack.com/"})
                }
                ("GET", "/api/conversations.info?channel=C1234", Some("Bearer fixture")) => {
                    json!({"ok":true,"channel":{"id":"C1234","is_archived":false}})
                }
                ("GET", "/api/v10/invites/demo-code", Some("Bot fixture")) => {
                    json!({"code":"demo-code","guild":{"id":"1234"},"channel":{"id":"4556"}})
                }
                ("GET", "/api/v10/channels/4556", Some("Bot fixture")) => {
                    json!({"id":"4556","guild_id":"1234","type":0})
                }
                ("GET", "/prefix/_matrix/client/v3/directory/room/%23desk:example.org", Some("Bearer fixture")) => {
                    json!({"room_id":"!room:example.org","servers":["never-contact.example"]})
                }
                ("GET", "/prefix/api/v4/teams/name/ops/channels/name/frontend", Some("Bearer fixture")) => {
                    json!({"name":"frontend","id":"a1234567890123456789012345"})
                }
                ("GET", "/prefix/api/v4/posts/b1234567890123456789012345", Some("Bearer fixture")) => {
                    json!({"id":"b1234567890123456789012345","channel_id":"a1234567890123456789012345"})
                }
                ("GET", "/prefix/api/v4/channels/a1234567890123456789012345", Some("Bearer fixture")) => {
                    json!({"id":"a1234567890123456789012345","team_id":"c1234567890123456789012345"})
                }
                ("GET", "/prefix/api/v4/teams/name/ops", Some("Bearer fixture")) => {
                    json!({"id":"c1234567890123456789012345"})
                }
                _ => panic!("unexpected fixture request: {path}"),
            };
            Json(room)
        }
    });
    let server = serve(app).await;
    let origin = &server.origin;
    let prefix = format!("{origin}/prefix");
    let channel = format!("{prefix}/ops/channels/frontend");
    let permalink = format!("{prefix}/ops/pl/b1234567890123456789012345");
    for (provider, link, own_server, token, expected) in [
        (
            Provider::Telegram,
            "https://t.me/public_chat/12",
            None,
            "1:fixture",
            Ok("-1000000001234"),
        ),
        (
            Provider::Telegram,
            "https://t.me/alternate",
            None,
            "1:fixture",
            Ok("-1000000001234"),
        ),
        (
            Provider::Telegram,
            "https://t.me/unrelated",
            None,
            "1:fixture",
            Err(SelectionError::LookupFailed),
        ),
        (
            Provider::Slack,
            "https://app.slack.com/client/T1234/C1234",
            None,
            "fixture",
            Ok("C1234"),
        ),
        (
            Provider::Slack,
            "slack://channel?team=T1234&id=C1234",
            None,
            "fixture",
            Ok("C1234"),
        ),
        (
            Provider::Slack,
            "https://ops.slack.com/archives/C1234/p12345",
            None,
            "fixture",
            Ok("C1234"),
        ),
        (
            Provider::Slack,
            "https://app.slack.com/client/T9999/C1234",
            None,
            "fixture",
            Err(SelectionError::WrongServer),
        ),
        (
            Provider::Discord,
            "https://discord.gg/demo-code",
            None,
            "fixture",
            Ok("4556"),
        ),
        (
            Provider::Discord,
            "https://discord.com/channels/1234/4556/7889",
            None,
            "fixture",
            Ok("4556"),
        ),
        (
            Provider::Discord,
            "https://discord.com/channels/1235/4556",
            None,
            "fixture",
            Err(SelectionError::WrongServer),
        ),
        (
            Provider::Matrix,
            "https://matrix.to/#/#desk:example.org?via=ignored.example",
            Some(prefix.as_str()),
            "fixture",
            Ok("!room:example.org"),
        ),
        (
            Provider::Mattermost,
            channel.as_str(),
            Some(prefix.as_str()),
            "fixture",
            Ok("a1234567890123456789012345"),
        ),
        (
            Provider::Mattermost,
            permalink.as_str(),
            Some(prefix.as_str()),
            "fixture",
            Ok("a1234567890123456789012345"),
        ),
    ] {
        let reference = ChatReference::parse(provider, link, own_server).unwrap();
        assert!(reference.exact_id().is_none());
        let result = lookup::resolve(reference.destination, Some(token), Some(origin)).await;
        assert_eq!(result.as_deref().map_err(|error| *error), expected);
    }
    assert_eq!(calls.lock().unwrap().len(), 19);
    assert_eq!(
        ChatReference::parse(
            Provider::Mattermost,
            "https://other.example/ops/channels/general",
            Some(&prefix)
        )
        .err(),
        Some(SelectionError::WrongServer),
    );
}

#[tokio::test]
async fn lookup_refuses_redirects_and_oversized_responses() {
    let app = Router::new().fallback(|request: Request| async move {
        match request.uri().path() {
            "/api/v10/invites/redirect" => Response::builder()
                .status(302)
                .header("location", "/must-not-follow")
                .body(Body::empty())
                .unwrap(),
            "/api/v10/invites/oversize" => Response::new(Body::from(" ".repeat(65_537))),
            _ => panic!("unexpected request"),
        }
    });
    let server = serve(app).await;
    for code in ["redirect", "oversize"] {
        let reference = ChatReference::parse(
            Provider::Discord,
            &format!("https://discord.gg/{code}"),
            None,
        )
        .unwrap();
        assert_eq!(
            lookup::resolve(reference.destination, Some("fixture"), Some(&server.origin)).await,
            Err(SelectionError::LookupFailed)
        );
    }
}

#[tokio::test]
async fn mattermost_teamless_direct_post_links_select_the_exact_channel_only() {
    const CHANNEL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const POST: &str = "cccccccccccccccccccccccccc";
    for (kind, team, returned_id, expected) in [
        ("D", Some(""), CHANNEL, Ok(CHANNEL)),
        ("G", Some(""), CHANNEL, Ok(CHANNEL)),
        ("O", Some(""), CHANNEL, Err(SelectionError::WrongServer)),
        ("D", None, CHANNEL, Err(SelectionError::WrongServer)),
        ("D", Some(OTHER), CHANNEL, Err(SelectionError::WrongServer)),
        ("G", Some(""), OTHER, Err(SelectionError::WrongServer)),
    ] {
        let app = Router::new().fallback(move |request: Request| async move {
            assert_eq!(request.method().as_str(), "GET");
            assert_eq!(request.headers()["authorization"], "Bearer fixture");
            let route = request.uri().path().strip_prefix("/api/v4/").unwrap();
            Json(match route.split_once('/').unwrap() {
                ("posts", POST) => json!({"id":POST,"channel_id":CHANNEL,"root_id":""}),
                ("channels", CHANNEL) => {
                    json!({"id":returned_id,"type":kind,"team_id":team})
                }
                _ => panic!("unexpected Mattermost lookup {route}"),
            })
        });
        let fixture = serve(app).await;
        let link = format!("{}/engineering/pl/{POST}", fixture.origin);
        let parse =
            || ChatReference::parse(Provider::Mattermost, &link, Some(&fixture.origin)).unwrap();
        assert_eq!(
            parse()
                .resolve(Some("fixture"))
                .await
                .as_deref()
                .map_err(|error| *error),
            expected
        );
        assert_eq!(
            parse().resolve_mattermost_thread("fixture").await,
            Err(SelectionError::WrongServer)
        );
    }
}

#[tokio::test]
async fn mattermost_thread_permalink_requires_an_exact_root_in_the_verified_channel() {
    const CHANNEL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TEAM: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ROOT: &str = "cccccccccccccccccccccccccc";
    const REPLY: &str = "dddddddddddddddddddddddddd";
    const NO_ROOT: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
    const WRONG_ROOT: &str = "ffffffffffffffffffffffffff";
    const BROKEN_REPLY: &str = "gggggggggggggggggggggggggg";
    let app = Router::new().fallback(|request: Request| async move {
        assert_eq!(request.headers()["authorization"], "Bearer fixture");
        assert!(request.uri().query().is_none());
        let route = request
            .uri()
            .path()
            .strip_prefix("/instance/api/v4/")
            .unwrap();
        Json(match route.split_once('/').unwrap() {
            ("posts", ROOT) => json!({"id":ROOT,"channel_id":CHANNEL,"root_id":""}),
            ("posts", REPLY) => json!({"id":REPLY,"channel_id":CHANNEL,"root_id":ROOT}),
            ("posts", NO_ROOT) => json!({"id":NO_ROOT,"channel_id":CHANNEL}),
            ("posts", WRONG_ROOT) => json!({"id":WRONG_ROOT,"channel_id":TEAM,"root_id":""}),
            ("posts", BROKEN_REPLY) => {
                json!({"id":BROKEN_REPLY,"channel_id":CHANNEL,"root_id":WRONG_ROOT})
            }
            ("channels", CHANNEL) => json!({"id":CHANNEL,"team_id":TEAM}),
            ("teams", "name/engineering") => json!({"id":TEAM,"name":"engineering"}),
            _ => panic!("unexpected Mattermost lookup {route}"),
        })
    });
    let fixture = serve(app).await;
    let site = format!("{}/instance", fixture.origin);
    for (post, expected) in [
        (
            ROOT,
            Ok(MattermostThread {
                team_id: TEAM.into(),
                channel_id: CHANNEL.into(),
                root_id: ROOT.into(),
            }),
        ),
        (
            REPLY,
            Ok(MattermostThread {
                team_id: TEAM.into(),
                channel_id: CHANNEL.into(),
                root_id: ROOT.into(),
            }),
        ),
        (NO_ROOT, Err(SelectionError::LookupFailed)),
        (BROKEN_REPLY, Err(SelectionError::LookupFailed)),
    ] {
        let link = format!("{site}/engineering/pl/{post}?thread=1");
        let reference = ChatReference::parse(Provider::Mattermost, &link, Some(&site)).unwrap();
        assert_eq!(
            reference.resolve_mattermost_thread("fixture").await,
            expected
        );
    }
    let channel = ChatReference::parse(Provider::Mattermost, CHANNEL, Some(&site)).unwrap();
    assert_eq!(
        channel.resolve_mattermost_thread("fixture").await,
        Err(SelectionError::InvalidReference)
    );
}

struct Fixture {
    origin: String,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn serve(app: Router) -> Fixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fixture { origin, handle }
}
