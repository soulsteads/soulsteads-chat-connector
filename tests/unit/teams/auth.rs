use super::*;
use base64::engine::general_purpose::STANDARD;
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use serde_json::json;

// Generated disposable test key; never used or loaded outside tests.
const PRIVATE_KEY: &str = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDIczoQPk2pOdgaMZiiL/qjW80uVYfwiPVVdpFtZjhArJ9TI+yGX93necyh710f0nVi6/HzDZRGE69E43nFBAJCcxdRHJDBGNXcWdzgEX8/IrkHTbLlW4TPXg/c6Z4hMrGgpZqCscUBNoEw0in7oFiQPRZNSlUbUV9hRlMgN+eMGV+OLkKYFKuvb/O4KcxhN07iMV4A9sf8flokHJaV6HdRzZgbZ5LU4g8T7g39dBHcxUpBH/2fG4tiy4+K3n+NxQQVFtY4enAViS0Gwi8PQXnAUMLQMFJwlmLDFlBUJX18hwVftYOTE9INC3k/pQlTg0pWtRk+PtsWaxAKTCVjTw4TAgMBAAECggEAHLmCbxR2jZMX+Dz2Ofu1J5a+su6X0ezWd15L3ckBs6bpGAF0Yhc31fV60RPbnPVMVBYqsGFYR6iHe9A7QXPfHQWgKEP3LGyyLOcFw2hOe04vBLBqO/re79ZzYH1r5yb8FGDW4Pa3nAJjBgt/76qdNmJCoWXPB2CkUezBecL5H/a77iuFQxqjbg76CZGHRw9xx2Ask1aYH4a/12lpt0pYnZ43ya6eFNndokuH4yKn7i7quOIK4z5xbO5lxvLrN/wwnhuQawWim9EVLgyZ8mc+YLmqSoeil63BpmJoZT1z20qf4plPV1TbMe8TGbOKEYh0dOJofWBMOVtL9+/MHRtjWQKBgQDnL9k4HARi2Q0fqbncw8ka7ocmAm8on1MrOp8uwEbVEQJLlyuscAXboHX8zwcUP23qkwC8mjkpOnjsG22M9pvcp9YwtpXEAZ1ft7MHPFOYIZ73JYMSrAZuitAlRoiGkpUDWhJI0pSfbxLN7f4JoPTJwGLRliCVAhpgA0gbrxG+yQKBgQDd9tiNZ5vSIlTQlGX2qK6pFlpWpXUWcLP4kUYYH+HilaesoicpnWHrPQdm58iedXrJDdjuzI8QB87ZwKA5Jvdq8D09DLvjvcrDuUrTL4IXwaqO1Wghn/HDSWCZ+nfSaGYgBxqxPdqtWuTdZjcYM3nap3+BaP4wAl1hnIW/PGWH+wKBgQCXS1gDgUpZiiQtiXyJ/lL43gryE/u9AO+Dxdxw0wJH49a1s1uwgKtEvPEaHj5KwOvk7Ik55E/uLEcAdT6vVqBPukLRJFxEpq3f+y8dWBx43d/Ta+goaw3Wf9+R1WP5daoxRFvc7nq3EBClVc+/a2dnNRE2ieIOwg6SsPMasuqRCQKBgBUE0RDi5NCLS7jMtLMc2h1M7pUR6fqMBZ7eMuMJ8dwBC/W/DTJVovYhu1e1TzwiJ9RuKULDwDBmbOIV6ZY/6GIKCeKEGC7CxDawjzNcZldVkY8hClFU0hIKGsm5/CrClBkoUxDBqLmNx+pnSYRTK5DXF63rgVaOgsVBizDGyV6NAoGBAI8DH5nM3unJSmL8qvqZXcFz7Djpvf+EY2T7s7x95wzRuynYjWnGx9jmef77qyfVaVS2xnLFDXPaBXVVxFyuTTb7UsXMuc4usJ3xHFQSUvswJ3rZSzjkjS7AayMWat0w4A3x2Oqapgq/rjHtOlEdkaah//Z00PWAcQP3vR83J4PB";
const MODULUS: &str = "yHM6ED5NqTnYGjGYoi_6o1vNLlWH8Ij1VXaRbWY4QKyfUyPshl_d53nMoe9dH9J1Yuvx8w2URhOvRON5xQQCQnMXURyQwRjV3Fnc4BF_PyK5B02y5VuEz14P3OmeITKxoKWagrHFATaBMNIp-6BYkD0WTUpVG1FfYUZTIDfnjBlfji5CmBSrr2_zuCnMYTdO4jFeAPbH_H5aJByWleh3Uc2YG2eS1OIPE-4N_XQR3MVKQR_9nxuLYsuPit5_jcUEFRbWOHpwFYktBsIvD0F5wFDC0DBScJZiwxZQVCV9fIcFX7WDkxPSDQt5P6UJU4NKVrUZPj7bFmsQCkwlY08OEw";
const AUD: &str = "11111111-2222-3333-4444-555555555555";
const URL: &str = "https://smba.trafficmanager.net/teams/";
const NOW: u64 = 1_800_000_000;

fn header() -> serde_json::Value {
    json!({"alg":"RS256","kid":"fixture-key","typ":"JWT"})
}

fn claims() -> serde_json::Value {
    json!({"iss":ISSUER,"aud":AUD,"exp":NOW+900,"nbf":NOW-30,"serviceurl":URL})
}

fn token(header: &serde_json::Value, claims: &str) -> String {
    let private_key = STANDARD.decode(PRIVATE_KEY).unwrap();
    let key = RsaKeyPair::from_pkcs8(&private_key).unwrap();
    let data = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        data.as_bytes(),
        &mut signature,
    )
    .unwrap();
    format!("Bearer {data}.{}", URL_SAFE_NO_PAD.encode(signature))
}

fn metadata() -> serde_json::Value {
    json!({"issuer":ISSUER,"jwks_uri":JWKS_URL,"id_token_signing_alg_values_supported":["RS256"]})
}

fn key(channel: &str, kid: &str) -> serde_json::Value {
    json!({"kty":"RSA","use":"sig","kid":kid,"endorsements":[channel],"n":MODULUS,"e":"AQAB"})
}

fn keys() -> TeamsSigningKeys {
    TeamsSigningKeys::from_provider_documents(
        metadata().to_string().as_bytes(),
        json!({"keys":[key(CHANNEL,"fixture-key"),key("webchat","other-key")]})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
}

#[test]
fn signed_teams_messages_distinguish_main_from_existing_threads() {
    use crate::{
        ChatContext, Provider,
        access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
        teams::Teams,
    };

    let connector = Teams::new(URL, "bot", AUD, "tenant", "fixture.token").unwrap();
    let keys = keys();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut claims = claims();
    claims["exp"] = json!(now + 900);
    claims["nbf"] = json!(now - 30);
    let signed = token(&header(), &claims.to_string());
    let mut activity = json!({
        "id":"original-root","type":"message","channelId":"msteams","serviceUrl":URL,
        "recipient":{"id":"bot"},"from":{"id":"actor","role":"user"},
        "conversation":{"id":"wire-conversation","conversationType":"channel","tenantId":"tenant"},
        "channelData":{"tenant":{"id":"tenant"},"channel":{"id":"source-channel"},"replyChain":{"id":"original-root"}},
        "text":"hello"
    });
    let receive = |activity: &serde_json::Value| {
        connector.ingest(&keys, &signed, &serde_json::to_vec(activity).unwrap())
    };
    let main = receive(&activity).unwrap().unwrap();
    activity["id"] = json!("thread-reply");
    let thread = receive(&activity).unwrap().unwrap();
    assert_eq!(main.context(), ChatContext::Main);
    assert_eq!(thread.context(), ChatContext::Thread("original-root"));
    let select = |context| AccessRule {
        provider: Provider::Teams,
        conversation: "source-channel",
        context,
        sender: SenderScope::Exact("actor"),
        interaction: Interaction::Text,
    };
    let main_rules = [select(ContextScope::Main)];
    let thread_rules = [select(ContextScope::Thread("original-root"))];
    let main_policy = AccessPolicy::new(&main_rules);
    let thread_policy = AccessPolicy::new(&thread_rules);
    assert!(main_policy.allows(&main, Interaction::Text));
    assert!(!main_policy.allows(&thread, Interaction::Text));
    assert!(!thread_policy.allows(&main, Interaction::Text));
    assert!(thread_policy.allows(&thread, Interaction::Text));

    activity["id"] = json!("original-root");
    activity["replyToId"] = json!("contradictory-parent");
    assert!(matches!(receive(&activity), Err(Error::Unsupported)));
    activity["replyToId"] = serde_json::Value::Null;
    activity["channelData"]["replyChain"] = json!({"id":7});
    assert!(matches!(receive(&activity), Err(Error::Payload)));
}

#[test]
fn verifies_signature_issuer_exact_app_window_service_url_and_channel() {
    let keys = keys();
    let accept = |authorization: &str, app, channel, service| {
        keys.verify_at(authorization, app, channel, service, NOW)
            .is_ok()
    };
    let good = token(&header(), &claims().to_string());
    assert!(accept(&good, AUD, CHANNEL, URL));
    assert!(!accept(&good, "other", CHANNEL, URL));
    assert!(!accept(&good, AUD, "webchat", URL));
    assert!(!accept(
        &good,
        AUD,
        CHANNEL,
        "https://smba.trafficmanager.net/teams"
    ));
    assert!(!accept(
        &good,
        AUD,
        CHANNEL,
        "https://smba.trafficmanager.net/other/"
    ));
    assert!(!accept(&good.replace("Bearer ", "Bot "), AUD, CHANNEL, URL));
    for (field, value) in [
        ("iss", json!("https://login.microsoftonline.com")),
        ("aud", json!([AUD])),
        ("nbf", json!(NOW + 301)),
        ("exp", json!(NOW - 301)),
    ] {
        let mut mutant = claims();
        mutant[field] = value;
        assert!(!accept(
            &token(&header(), &mutant.to_string()),
            AUD,
            CHANNEL,
            URL
        ));
    }
    for (field, value) in [
        ("alg", json!("HS256")),
        ("kid", json!("other-key")),
        ("jku", json!("https://other.example/keys")),
        ("crit", json!(["test-crit"])),
    ] {
        let mut mutant = header();
        mutant[field] = value;
        assert!(!accept(
            &token(&mutant, &claims().to_string()),
            AUD,
            CHANNEL,
            URL
        ));
    }
    let mut expired = claims();
    expired["nbf"] = json!(NOW - 1000);
    expired["exp"] = json!(NOW - 301);
    assert!(!accept(
        &token(&header(), &expired.to_string()),
        AUD,
        CHANNEL,
        URL
    ));
    expired["exp"] = json!(NOW - 299);
    assert!(accept(
        &token(&header(), &expired.to_string()),
        AUD,
        CHANNEL,
        URL
    ));
    let repeated = format!(
        "{},\"aud\":\"other\"}}",
        claims().to_string().trim_end_matches('}')
    );
    assert!(!accept(&token(&header(), &repeated), AUD, CHANNEL, URL));
    let (prefix, good_signature) = good.rsplit_once('.').unwrap();
    let mut changed_signature = decode_b64(good_signature).unwrap();
    changed_signature[0] ^= 1;
    let tampered = format!("{prefix}.{}", URL_SAFE_NO_PAD.encode(changed_signature));
    assert!(!accept(&tampered, AUD, CHANNEL, URL));
}

#[test]
fn rejects_replaced_discovery_unknown_channels_duplicate_keys_and_stale_cache() {
    let mut replaced = metadata();
    replaced["jwks_uri"] = json!("https://other.example/keys");
    let valid = json!({"keys":[key(CHANNEL,"fixture-key")]});
    assert!(
        TeamsSigningKeys::from_provider_documents(
            replaced.to_string().as_bytes(),
            valid.to_string().as_bytes(),
        )
        .is_err()
    );
    for bad in [
        json!({"keys":[key("webchat","fixture-key")]}),
        json!({"keys":[key(CHANNEL,"fixture-key"),key("webchat","fixture-key")]}),
    ] {
        assert!(
            TeamsSigningKeys::from_provider_documents(
                metadata().to_string().as_bytes(),
                bad.to_string().as_bytes(),
            )
            .is_err()
        );
    }
    let mut keys = keys();
    keys.loaded = Instant::now() - CACHE_LIFETIME;
    assert!(
        keys.verify_at(
            &token(&header(), &claims().to_string()),
            AUD,
            CHANNEL,
            URL,
            NOW
        )
        .is_err()
    );
}

fn targeted_activity(service: &str) -> serde_json::Value {
    json!({
        "type":"message", "channelId":"msteams", "serviceUrl":service,
        "id":"private-prompt-42", "recipient":{"id":"bot","isTargeted":true},
        "from":{"id":"human", "role":"user"},
        "conversation":{"id":"group-wire-id","tenantId":"tenant","conversationType":"groupChat"},
        "channelData":{"tenant":{"id":"tenant"},"chat":{"id":"group-policy-id"}},
        "text":"reasoning high"
    })
}

fn targeted_bearer(service: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let claims = json!({"iss":ISSUER,"aud":AUD,"nbf":now-30,"exp":now+900,"serviceurl":service});
    token(&header(), &claims.to_string())
}

#[tokio::test]
async fn signed_slash_invocation_uses_only_the_microsoft_private_rest_route() {
    use crate::{
        Provider,
        access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
        commands::{CommandCatalog, CommandSpec},
        teams::{Teams, TeamsSlashCommands, TeamsSlashScope},
        test_support::server,
    };
    // Like other Teams transport tests, substitute only the HTTP origin in this
    // test. The public constructor still rejects insecure URLs in production.
    let (origin, calls) = server(vec![(201, "", json!({"id":"private-reply"}).to_string())]);
    let service = format!("{origin}/connector/");
    let mut teams = Teams::new(URL, "bot", AUD, "tenant", "fixture-token").unwrap();
    teams.service = reqwest::Url::parse(&service).unwrap();
    let bearer = targeted_bearer(&service);
    let keyset = keys();
    let entries = [CommandSpec {
        name: "reasoning",
        description: "Set reasoning effort",
    }];
    let commands = TeamsSlashCommands::new(
        CommandCatalog::new(&entries).unwrap(),
        &[TeamsSlashScope::GroupChat],
    )
    .unwrap();
    let rule = AccessRule {
        provider: Provider::Teams,
        conversation: "group-policy-id",
        context: ContextScope::Main,
        sender: SenderScope::Exact("human"),
        interaction: Interaction::Command,
    };
    let rules = [rule];
    let policy = AccessPolicy::new(&rules);
    let original = targeted_activity(&service);
    let original_body = original.to_string();
    assert!(
        teams
            .ingest(&keyset, &bearer, original_body.as_bytes())
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        teams.ingest_slash(
            &keyset,
            "Bearer fake",
            original_body.as_bytes(),
            &commands,
            &policy
        ),
        Err(Error::Authentication)
    ));
    for (key, value) in [
        ("recipient", json!({"id":"bot","isTargeted":"true"})),
        ("recipient", json!({"id":"bot","isTargeted":false})),
        ("from", json!({"id":"other","role":"user"})),
        ("from", json!({"id":"human","role":"bot"})),
        ("text", json!("unknown high")),
        ("text", json!("reasoning\nhigh")),
        ("value", json!({"choice":"fake"})),
    ] {
        let mut changed = original.clone();
        changed[key] = value;
        assert!(
            teams
                .ingest_slash(
                    &keyset,
                    &bearer,
                    changed.to_string().as_bytes(),
                    &commands,
                    &policy
                )
                .unwrap()
                .is_none()
        );
        if changed["recipient"]["isTargeted"] == "true" {
            assert!(
                teams
                    .ingest(&keyset, &bearer, changed.to_string().as_bytes())
                    .unwrap()
                    .is_none()
            );
        }
    }
    for changed in [
        json!({"tenant":{"id":"wrong-tenant"},"chat":{"id":"group-policy-id"}}),
        json!({"tenant":{"id":"tenant"},"chat":{"id":"wrong-room"}}),
        json!({"tenant":{"id":"tenant"},"chat":{"id":"group-policy-id"},"replyChain":{"id":"wrong-thread"}}),
    ] {
        let mut activity = original.clone();
        activity["channelData"] = changed;
        let result = teams.ingest_slash(
            &keyset,
            &bearer,
            activity.to_string().as_bytes(),
            &commands,
            &policy,
        );
        assert!(matches!(result, Ok(None) | Err(Error::WrongDestination)));
    }
    let mut legacy = original.clone();
    legacy["replyToId"] = json!("ambiguous-thread");
    assert!(matches!(
        teams.ingest_slash(
            &keyset,
            &bearer,
            legacy.to_string().as_bytes(),
            &commands,
            &policy
        ),
        Err(Error::Unsupported)
    ));

    let wrong_scope = TeamsSlashCommands::new(
        CommandCatalog::new(&entries).unwrap(),
        &[TeamsSlashScope::Team],
    )
    .unwrap();
    let non_command_rules = [AccessRule {
        interaction: Interaction::Text,
        ..rule
    }];
    for (menu, grants) in [
        (&wrong_scope, policy),
        (&commands, AccessPolicy::new(&non_command_rules)),
    ] {
        assert!(
            teams
                .ingest_slash(&keyset, &bearer, original_body.as_bytes(), menu, &grants)
                .unwrap()
                .is_none()
        );
    }
    let mut channel = original.clone();
    channel["conversation"] =
        json!({"id":"thread-wire-id","tenantId":"tenant","conversationType":"channel"});
    channel["channelData"] = json!({"tenant":{"id":"tenant"},"channel":{"id":"channel-allowlist-id"},"replyChain":{"id":"root-1"}});
    channel["text"] = json!("/reasoning medium");
    let channel_rules = [AccessRule {
        conversation: "channel-allowlist-id",
        context: ContextScope::Thread("root-1"),
        ..rule
    }];
    let channel_body = channel.to_string();
    let admitted = teams
        .ingest_slash(
            &keyset,
            &bearer,
            channel_body.as_bytes(),
            &wrong_scope,
            &AccessPolicy::new(&channel_rules),
        )
        .unwrap()
        .unwrap();
    assert_eq!(admitted.context(), crate::ChatContext::Thread("root-1"));
    assert_eq!(admitted.arguments(), "medium");
    // Teams includes a reply-chain root for top-level user messages too.
    // The policy must distinguish a self-root from an existing thread.
    let main_channel_rules = [AccessRule {
        context: ContextScope::Main,
        ..channel_rules[0]
    }];
    let main_channel_policy = AccessPolicy::new(&main_channel_rules);
    assert!(
        teams
            .ingest_slash(
                &keyset,
                &bearer,
                channel_body.as_bytes(),
                &wrong_scope,
                &main_channel_policy
            )
            .unwrap()
            .is_none()
    );

    let mut self_root = channel.clone();
    self_root["id"] = json!("root-1");
    let self_root_body = self_root.to_string();
    let admitted = teams
        .ingest_slash(
            &keyset,
            &bearer,
            self_root_body.as_bytes(),
            &wrong_scope,
            &main_channel_policy,
        )
        .unwrap()
        .unwrap();
    assert_eq!(admitted.context(), crate::ChatContext::Main);
    assert!(
        teams
            .ingest_slash(
                &keyset,
                &bearer,
                self_root_body.as_bytes(),
                &wrong_scope,
                &AccessPolicy::new(&channel_rules)
            )
            .unwrap()
            .is_none()
    );

    // Contradictory legacy pointers and malformed chains fail closed.
    let mut conflicting = self_root.clone();
    conflicting["replyToId"] = json!("another-root");
    assert!(matches!(
        teams.ingest_slash(
            &keyset,
            &bearer,
            conflicting.to_string().as_bytes(),
            &wrong_scope,
            &main_channel_policy
        ),
        Err(Error::Unsupported)
    ));
    for invalid_root in [json!({}), json!({"id": ""}), json!({"id": 42})] {
        let mut invalid = self_root.clone();
        invalid["channelData"]["replyChain"] = invalid_root;
        assert!(matches!(
            teams.ingest_slash(
                &keyset,
                &bearer,
                invalid.to_string().as_bytes(),
                &wrong_scope,
                &main_channel_policy
            ),
            Err(Error::Payload)
        ));
    }

    channel["channelData"]["meeting"] = json!({"id":"not-qualified"});
    assert!(
        teams
            .ingest_slash(
                &keyset,
                &bearer,
                channel.to_string().as_bytes(),
                &wrong_scope,
                &AccessPolicy::new(&channel_rules)
            )
            .unwrap()
            .is_none()
    );

    let slash = teams
        .ingest_slash(
            &keyset,
            &bearer,
            original_body.as_bytes(),
            &commands,
            &policy,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            slash.name(),
            slash.arguments(),
            slash.sender_id(),
            slash.conversation_id(),
            slash.event_id()
        ),
        (
            "reasoning",
            "high",
            "human",
            "group-policy-id",
            "private-prompt-42"
        )
    );
    let mut other = Teams::new(URL, "bot", AUD, "tenant", "fixture-token").unwrap();
    other.service = teams.service.clone();
    assert_eq!(
        other.reply_to_slash(&slash, "don't route").await,
        Err(Error::WrongDestination)
    );
    assert_eq!(
        teams
            .reply_to_slash(&slash, "New effort")
            .await
            .unwrap()
            .message_id,
        "private-reply"
    );
    let outbound = calls.recv().unwrap();
    assert_eq!(
        outbound.request,
        "POST /connector/v3/conversations/group-wire-id/activities?isTargetedActivity=true HTTP/1.1\r\n"
    );
    assert_eq!(outbound.body["recipient"], json!({"id":"human"}));
    assert_eq!(outbound.body["conversation"], json!({"id":"group-wire-id"}));
    assert_eq!(
        outbound.body["entities"],
        json!([{"type":"targetedMessageInfo","messageId":"private-prompt-42"}])
    );
    assert!(outbound.body.get("replyToId").is_none());
    assert!(
        outbound
            .headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case("authorization: bearer fixture-token"))
    );
}

#[tokio::test]
async fn failed_targeted_reply_never_falls_back_or_retries() {
    use crate::{
        Provider,
        access::{AccessPolicy, AccessRule, ContextScope, Interaction, SenderScope},
        commands::{CommandCatalog, CommandSpec},
        teams::{Teams, TeamsSlashCommands, TeamsSlashScope},
        test_support::server,
    };
    // A second response is available to catch any accidental retry/fallback.
    let (origin, calls) = server(vec![(403, "", "{}".into()), (500, "", "{}".into())]);
    let mut teams = Teams::new(URL, "bot", AUD, "tenant", "fixture-token").unwrap();
    teams.service = reqwest::Url::parse(&origin).unwrap();
    let bearer = targeted_bearer(&origin);
    let rules = [AccessRule {
        provider: Provider::Teams,
        conversation: "group-policy-id",
        context: ContextScope::Main,
        sender: SenderScope::Exact("human"),
        interaction: Interaction::Command,
    }];
    let entries = [CommandSpec {
        name: "reasoning",
        description: "Set reasoning effort",
    }];
    let commands = TeamsSlashCommands::new(
        CommandCatalog::new(&entries).unwrap(),
        &[TeamsSlashScope::GroupChat],
    )
    .unwrap();
    let activity = targeted_activity(&origin).to_string();
    let invocation = teams
        .ingest_slash(
            &keys(),
            &bearer,
            activity.as_bytes(),
            &commands,
            &AccessPolicy::new(&rules),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        teams.reply_to_slash(&invocation, "New effort").await,
        Err(Error::Rejected(403))
    );
    assert!(
        calls
            .recv()
            .unwrap()
            .request
            .contains("?isTargetedActivity=true")
    );
    assert!(calls.recv_timeout(Duration::from_millis(75)).is_err());
    // End the fixture cleanly: this is a separate explicit request, not a retry.
    assert_eq!(
        teams
            .reply_to_slash(&invocation, "second explicit call")
            .await,
        Err(Error::Rejected(500))
    );
    assert!(
        calls
            .recv()
            .unwrap()
            .request
            .contains("?isTargetedActivity=true")
    );
}
