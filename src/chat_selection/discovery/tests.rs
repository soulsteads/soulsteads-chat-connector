use super::*;
use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn slack_keeps_narrow_scopes_and_pages_only_the_saved_bots_rooms() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.method(), "GET");
        assert_eq!(request.headers()["authorization"], "Bearer fixture");
        assert_eq!(request.uri().path(), "/api/users.conversations");
        let query = parse_query(&request);
        assert!(
            query
                .iter()
                .any(|(key, value)| key == "exclude_archived" && value == "true")
        );
        let kind = query
            .iter()
            .find(|(field, _)| field == "types")
            .unwrap()
            .1
            .as_str();
        let cursor = query
            .iter()
            .find(|(field, _)| field == "cursor")
            .map(|(_, value)| value.as_str());
        let response = match (kind, cursor) {
            ("public_channel", None) => json!({"ok":true,"channels":[
                {"id":"C111","name":"release\u{202e}\nops","is_member":true},
                {"id":"C999","name":"not joined","is_member":false},
                {"id":"C998","name":"archived","is_archived":true}],
                "response_metadata":{"next_cursor":"next_fixture="}}),
            ("public_channel", Some("next_fixture=")) => {
                json!({"ok":true,"channels":[{"id":"C222","name":"platform"}]})
            }
            ("private_channel" | "mpim", None) => json!({"ok":false,"error":"missing_scope"}),
            ("im", None) => {
                json!({"ok":true,"channels":[{"id":"D001","is_im":true,"user":"U_NEVER_EXPOSED"}]})
            }
            _ => panic!("unexpected pagination"),
        };
        Json(response).into_response()
    })
    .await;
    let first = fixture.page(Provider::Slack, None, false).await.unwrap();
    assert_eq!(
        first.rooms,
        [row("C111", Some("releaseops"), ChatKind::Channel)]
    );
    assert!(!first.partial);
    let second = fixture
        .page(Provider::Slack, first.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(
        second.rooms,
        [row("C222", Some("platform"), ChatKind::Channel)]
    );
    let third = fixture
        .page(Provider::Slack, second.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(third.rooms, [row("D001", None, ChatKind::Direct)]);
    assert!(third.partial && third.next_cursor.is_none());
    assert_eq!(
        serde_json::to_value(&third.rooms[0]).unwrap()["kind"],
        "direct"
    );
}

#[tokio::test]
async fn slack_preserves_incomplete_scope_across_pages_and_rejects_cursor_cycles() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.uri().path(), "/api/users.conversations");
        let query = parse_query(&request);
        let parameter = |key| query.iter().find(|(field, _)| field == key).map(|(_, value)| value.as_str());
        Json(match (parameter("types"), parameter("cursor")) {
            (Some("public_channel"), None) => json!({"ok":false,"error":"missing_scope"}),
            (Some("private_channel"), None) => json!({"ok":true,"channels":[{"id":"G101"}],"response_metadata":{"next_cursor":"cursor-a"}}),
            (Some("private_channel"), Some("cursor-a")) => json!({"ok":true,"channels":[{"id":"G102"}],"response_metadata":{"next_cursor":"cursor-b"}}),
            (Some("private_channel"), Some("cursor-b")) => json!({"ok":true,"channels":[{"id":"G103"}],"response_metadata":{"next_cursor":"cursor-a"}}),
            _ => panic!("unexpected chat list query"),
        })
    }).await;
    let first = fixture.page(Provider::Slack, None, false).await.unwrap();
    assert_eq!(first.rooms, [row("G101", None, ChatKind::Channel)]);
    assert!(first.partial);
    let second = fixture
        .page(Provider::Slack, first.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(second.rooms, [row("G102", None, ChatKind::Channel)]);
    assert!(second.partial);
    assert_eq!(
        fixture
            .page(Provider::Slack, second.next_cursor.as_ref(), false)
            .await
            .err(),
        Some(DiscoveryError::LookupFailed)
    );
}

#[tokio::test]
async fn discord_filters_hidden_channels_by_verified_member_and_effective_permissions() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.method(), "GET");
        assert_eq!(request.headers()["authorization"], "Bot fixture");
        let response = match request.uri().path() {
            "/api/v10/users/@me" => json!({"id":"90","bot":true}),
            "/api/v10/users/@me/guilds" if request.uri().query().is_some_and(|query| query.contains("after=100")) => json!([{"id":"110"}]),
            "/api/v10/users/@me/guilds" => json!([{"id":"100"},{"id":"110"}]),
            "/api/v10/guilds/100" => json!({"id":"100","name":" Team\u{202e} ","owner_id":"99","roles":[{"id":"100","permissions":"1024"},{"id":"101","permissions":"0"}]}),
            "/api/v10/guilds/100/members/90" => json!({"user":{"id":"90"},"roles":["101"]}),
            "/api/v10/guilds/110" => json!({"id":"110","owner_id":"99","roles":[{"id":"110","permissions":"1024"}]}),
            "/api/v10/guilds/110/members/90" => json!({"user":{"id":"90"},"roles":[]}),
            "/api/v10/guilds/110/channels" => json!([{"id":"210","guild_id":"110","type":0,"name":"general","permission_overwrites":[]}]),
            "/api/v10/guilds/100/channels" => json!([
                {"id":"200","guild_id":"100","type":0,"name":"general","permission_overwrites":[]},
                {"id":"201","type":0,"name":"staff","permission_overwrites":[{"id":"100","type":0,"allow":"0","deny":"1024"}]},
                {"id":"202","type":5,"name":"agent-ops","permission_overwrites":[{"id":"100","type":0,"allow":"0","deny":"1024"},{"id":"101","type":0,"allow":"1024","deny":"0"}]},
                {"id":"203","type":0,"name":"member-denied","permission_overwrites":[{"id":"101","type":0,"allow":"1024","deny":"0"},{"id":"90","type":1,"allow":"0","deny":"1024"}]},
                {"id":"204","type":0,"name":"unverified"},
                {"id":"205","type":2,"name":"voice","permission_overwrites":[]},
                {"id":"206","guild_id":"989","type":0,"name":"wrong guild","permission_overwrites":[]}
            ]),
            _ => panic!("unexpected fixture path"),
        };
        Json(response).into_response()
    }).await;
    let page = fixture.page(Provider::Discord, None, false).await.unwrap();
    assert_eq!(
        page.rooms,
        [
            row("200", Some("Team • #general"), ChatKind::Channel),
            row("202", Some("Team • #agent-ops"), ChatKind::Channel)
        ]
    );
    assert!(page.partial);
    let next = fixture
        .page(Provider::Discord, page.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(next.rooms, [row("210", Some("general"), ChatKind::Channel)]);
    assert!(next.partial && next.next_cursor.is_none());
}

#[tokio::test]
async fn saved_matrix_and_mattermost_list_joined_rooms_without_members_or_history() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.method(), "GET");
        assert_eq!(request.headers()["authorization"], "Bearer fixture");
        match request.uri().path() {
            "/prefix/api/v4/users/me/channels" => Json(json!([
                {"id":"c1234567890123456789012345","type":"O","team_id":"b1234567890123456789012345","display_name":"Engineering"},
                {"id":"a1234567890123456789012345","type":"D","team_id":"","display_name":"sensitive person"},
                {"id":"z1234567890123456789012345","type":"O","team_id":"b1234567890123456789012345","delete_at":1,"display_name":"archived"}
            ])).into_response(),
            "/prefix/api/v4/users/me/teams" => StatusCode::FORBIDDEN.into_response(),
            "/prefix/_matrix/client/v3/joined_rooms" => Json(json!({"joined_rooms":["!desk:example.org","!quiet:example.org"]})).into_response(),
            path if path.ends_with("desk:example.org/state/m.room.name") => Json(json!({"name":"Desk"})).into_response(),
            path if path.ends_with("quiet:example.org/state/m.room.name") => StatusCode::NOT_FOUND.into_response(),
            _ => panic!("unexpected fixture path"),
        }
    }).await;
    let matrix = fixture.page(Provider::Matrix, None, true).await.unwrap();
    assert_eq!(
        matrix.rooms,
        [
            row("!desk:example.org", Some("Desk"), ChatKind::Channel),
            row("!quiet:example.org", None, ChatKind::Channel)
        ]
    );
    let mattermost = fixture
        .page(Provider::Mattermost, None, true)
        .await
        .unwrap();
    assert_eq!(
        mattermost.rooms,
        [
            row("a1234567890123456789012345", None, ChatKind::Direct),
            row(
                "c1234567890123456789012345",
                Some("Engineering"),
                ChatKind::Channel
            )
        ]
    );
    let exact = discover_chats(
        Provider::Telegram,
        DiscoveryConnection {
            credential: Some("synthetic"),
            server: Some(&fixture.origin),
        },
        None,
    )
    .await;
    assert_eq!(exact.err(), Some(DiscoveryError::ManualSelectionRequired));
}

#[tokio::test]
async fn discord_finishes_each_guild_and_skips_a_guild_with_an_unavailable_channel_list() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.headers()["authorization"], "Bot fixture");
        let path = request.uri().path();
        let body = match path {
            "/api/v10/users/@me" => json!({"id":"90","bot":true}),
            "/api/v10/users/@me/guilds" => match parse_query(&request).iter().find(|(key, _)| key == "after").map(|(_, value)| value.as_str()) {
                None => json!([{"id":"110"},{"id":"100"}]),
                Some("100") => json!([{"id":"110"},{"id":"120"}]),
                Some("110") => json!([{"id":"120"}]),
                _ => panic!("unexpected guild continuation"),
            },
            "/api/v10/guilds/110/channels" => return StatusCode::FORBIDDEN.into_response(),
            "/api/v10/guilds/100/channels" => json!((200..226).map(|id| {
                json!({"id":id.to_string(),"name":"shared","type":0,"permission_overwrites":[]})
            }).collect::<Vec<_>>()),
            "/api/v10/guilds/120/channels" => json!([{"id":"390","name":"shared","type":0,"permission_overwrites":[]}]),
            path if path.ends_with("/members/90") => json!({"user":{"id":"90"},"roles":[]}),
            path if path.starts_with("/api/v10/guilds/") => {
                let id = path.rsplit('/').next().unwrap();
                json!({"id":id,"name":format!("Team {id}"),"owner_id":"99","roles":[{"id":id,"permissions":"1024"}]})
            },
            _ => panic!("unexpected Discord API path"),
        };
        Json(body).into_response()
    }).await;
    let first = fixture.page(Provider::Discord, None, false).await.unwrap();
    assert_eq!(first.rooms.len(), PAGE_SIZE);
    assert_eq!(
        first.rooms[0],
        row("200", Some("Team 100 • #shared"), ChatKind::Channel)
    );
    let remainder = fixture
        .page(Provider::Discord, first.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(
        remainder
            .rooms
            .iter()
            .map(|room| room.id.as_str())
            .collect::<Vec<_>>(),
        ["224", "225"]
    );
    let unavailable = fixture
        .page(Provider::Discord, remainder.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert!(unavailable.rooms.is_empty() && unavailable.partial);
    let last = fixture
        .page(Provider::Discord, unavailable.next_cursor.as_ref(), false)
        .await
        .unwrap();
    assert_eq!(
        last.rooms,
        [row("390", Some("Team 120 • #shared"), ChatKind::Channel)]
    );
    assert!(last.next_cursor.is_none());
}

#[tokio::test]
async fn mattermost_labels_channels_by_team_and_paginates_the_combined_inventory() {
    let fixture = Fixture::start(|request| async move {
        assert_eq!(request.headers()["authorization"], "Bearer fixture");
        let atlas = "a1234567890123456789012345";
        let beacon = "b1234567890123456789012345";
        Json(match request.uri().path() {
            "/prefix/api/v4/users/me/teams" => json!([
                {"id":atlas,"display_name":"Atlas\u{202e}"},
                {"id":beacon,"display_name":" ","name":"beacon"}
            ]),
            "/prefix/api/v4/users/me/channels" => json!((0..25).rev().map(|index| {
                let team = if index < 24 { atlas } else { beacon };
                json!({"id":format!("c{index:025}"),"team_id":team,"type":"O","display_name":"General"})
            }).collect::<Vec<_>>()),
            _ => panic!("chat listing requested unrelated records"),
        })
    }).await;
    let first = fixture
        .page(Provider::Mattermost, None, true)
        .await
        .unwrap();
    assert_eq!(first.rooms.len(), PAGE_SIZE);
    assert!(
        first
            .rooms
            .iter()
            .all(|room| room.label.as_deref() == Some("Atlas • General"))
    );
    let next = fixture
        .page(Provider::Mattermost, first.next_cursor.as_ref(), true)
        .await
        .unwrap();
    assert_eq!(next.rooms.len(), 1);
    assert_eq!(next.rooms[0].label.as_deref(), Some("beacon • General"));
    assert!(next.next_cursor.is_none());
}

#[tokio::test]
async fn continuations_are_provider_and_server_bound_and_redirects_are_refused() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let witness = seen.clone();
    let fixture = Fixture::start(move |request| {
        let seen = witness.clone();
        async move {
            seen.lock().unwrap().push(request.uri().path().to_owned());
            let mut redirect = StatusCode::FOUND.into_response();
            redirect
                .headers_mut()
                .insert("location", "/untrusted".parse().unwrap());
            redirect
        }
    })
    .await;
    let cursor = ChatCursor {
        server: Some(Url::parse("https://other.example").unwrap()),
        position: Position::Matrix {
            after: "!desk:example.org".into(),
        },
    };
    assert_eq!(
        fixture
            .page(Provider::Matrix, Some(&cursor), true)
            .await
            .err(),
        Some(DiscoveryError::InvalidCursor)
    );
    let cursor = ChatCursor {
        server: Some(Url::parse(&fixture.origin).unwrap()),
        ..cursor
    };
    assert_eq!(
        fixture
            .page(Provider::Slack, Some(&cursor), false)
            .await
            .err(),
        Some(DiscoveryError::InvalidCursor)
    );
    assert_eq!(
        fixture.page(Provider::Matrix, None, true).await.err(),
        Some(DiscoveryError::LookupFailed)
    );
    assert_eq!(
        *seen.lock().unwrap(),
        ["/prefix/_matrix/client/v3/joined_rooms"]
    );
    fn send_sync<T: Send + Sync>() {}
    send_sync::<ChatCursor>();
}

fn parse_query(request: &Request) -> Vec<(String, String)> {
    url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
        .into_owned()
        .collect()
}

struct Fixture {
    origin: String,
    task: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn start<H, T, F>(handler: H) -> Self
    where
        H: Fn(Request) -> F + Send + Sync + Clone + 'static,
        F: Future<Output = T> + Send + 'static,
        T: IntoResponse + 'static,
    {
        let router = Router::new().fallback(handler);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { origin, task }
    }

    async fn page(
        &self,
        provider: Provider,
        cursor: Option<&ChatCursor>,
        self_hosted: bool,
    ) -> Result<ChatPage, DiscoveryError> {
        let server = self_hosted.then(|| format!("{}/prefix", self.origin));
        discover(
            provider,
            DiscoveryConnection {
                credential: Some("fixture"),
                server: server.as_deref(),
            },
            cursor,
            Some(&self.origin),
        )
        .await
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
