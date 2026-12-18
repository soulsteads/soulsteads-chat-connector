use super::*;
use crate::{
    access::{AccessRule, ContextScope, SenderScope},
    slack::Ingress,
};
use hmac::{Hmac, Mac};
const SECRET: &str = "fixture-slack-secret";
const TS: &str = "1600000000";
const NOW: u64 = 1_600_000_000;
const MIME: &str = "application/x-www-form-urlencoded; charset=utf-8";
const RAW: &str = "token=deprecated&team_id=T10&api_app_id=A20&channel_id=C30&user_id=U40&command=%2Freasoning&text=high+caf%C3%A9%2B%26&response_url=https%3A%2F%2Ffixture.invalid%2Fopaque&trigger_id=123.456.abc&is_enterprise_install=false";
const SPEC: CommandSpec<'static> = CommandSpec {
    name: "reasoning",
    description: "Choose reasoning effort",
};
const RULE: AccessRule<'static> = AccessRule {
    provider: Provider::Slack,
    conversation: "C30",
    context: ContextScope::Main,
    sender: SenderScope::Exact("U40"),
    interaction: Interaction::Command,
};
fn hmac(body: &[u8]) -> String {
    let mut h = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    h.update(format!("v0:{TS}:").as_bytes());
    h.update(body);
    format!("v0={:x}", h.finalize().into_bytes())
}

#[test]
fn signed_form_preserves_arguments_and_refuses_scope_and_auth_mismatch() {
    let bot = Slack::new("xoxb-test-token", SECRET, "T10", "A20").unwrap();
    let catalog = CommandCatalog::new(&[SPEC]).unwrap();
    let policy = AccessPolicy::new(&[RULE]);
    let signature = hmac(RAW.as_bytes());
    let call = bot
        .slash_command_at(&catalog, TS, &signature, MIME, RAW.as_bytes(), NOW, &policy)
        .unwrap();
    assert_eq!(call.command, SPEC);
    assert_eq!(call.channel_id, "C30");
    assert_eq!(call.sender_id, "U40");
    assert_eq!(call.arguments, "high café+&");
    assert_eq!(call.replay_key.len(), 64);
    assert!(!format!("{call:?}").contains("123.456.abc"));
    assert!(!format!("{call:?}").contains("fixture.invalid"));
    assert_eq!(
        call.replay_key,
        bot.slash_command_at(&catalog, TS, &signature, MIME, RAW.as_bytes(), NOW, &policy)
            .unwrap()
            .replay_key
    );
    assert_eq!(
        bot.slash_command_at(
            &catalog,
            TS,
            &signature,
            MIME,
            RAW.as_bytes(),
            NOW + 301,
            &policy
        ),
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.slash_command_at(
            &catalog,
            TS,
            &signature,
            MIME,
            RAW.replace("U40", "U50").as_bytes(),
            NOW,
            &policy
        ),
        Err(Error::Authentication)
    );
    assert_eq!(
        bot.slash_command_at(
            &catalog,
            TS,
            &signature,
            "application/json",
            RAW.as_bytes(),
            NOW,
            &policy
        ),
        Err(Error::Payload)
    );
    for altered in [
        RAW.replace("T10", "T20"),
        RAW.replace("A20", "A21"),
        RAW.replace("C30", "C50"),
        RAW.replace("U40", "U50"),
        RAW.replace("reasoning", "unknown"),
        format!("{RAW}&thread_ts=110.000001"),
    ] {
        assert_eq!(
            bot.slash_command_at(
                &catalog,
                TS,
                &hmac(altered.as_bytes()),
                MIME,
                altered.as_bytes(),
                NOW,
                &policy
            ),
            Err(Error::WrongDestination)
        );
    }
    for malformed in [
        format!("{RAW}&user_id=U40"),
        format!("{RAW}&%74eam_id=T10"),
        RAW.replace("caf%C3%A9", "%FF"),
    ] {
        assert_eq!(
            bot.slash_command_at(
                &catalog,
                TS,
                &hmac(malformed.as_bytes()),
                MIME,
                malformed.as_bytes(),
                NOW,
                &policy
            ),
            Err(Error::Payload)
        );
    }
    for rule in [
        AccessRule {
            context: ContextScope::Thread("110.000001"),
            ..RULE
        },
        AccessRule {
            sender: SenderScope::AnyInConversation,
            ..RULE
        },
        AccessRule {
            interaction: Interaction::Text,
            ..RULE
        },
    ] {
        assert_eq!(
            bot.slash_command_at(
                &catalog,
                TS,
                &signature,
                MIME,
                RAW.as_bytes(),
                NOW,
                &AccessPolicy::new(&[rule])
            ),
            Err(Error::WrongDestination)
        );
    }
}

#[test]
fn manifest_copies_catalog_not_credentials_and_validates_slack_limits() {
    let catalog = CommandCatalog::new(&[SPEC]).unwrap();
    let mut callback = reqwest::Url::parse("https://example.invalid/slash").unwrap();
    let manifest = slack_slash_manifest_fragment(&catalog, callback.as_str()).unwrap();
    assert_eq!(
        manifest["oauth_config"]["scopes"]["bot"],
        json!(["commands"])
    );
    assert_eq!(
        manifest["features"]["slash_commands"][0],
        json!({"command":"/reasoning","description":SPEC.description,"url":"https://example.invalid/slash","should_escape":false})
    );
    callback.set_username("fixture-user").unwrap();
    callback.set_password(Some("fixture-password")).unwrap();
    assert_eq!(
        slack_slash_manifest_fragment(&catalog, callback.as_str()),
        Err(Error::Configuration)
    );
    assert!(slack_slash_manifest_fragment(&catalog, "http://example.invalid/").is_err());
    assert!(
        slack_slash_manifest_fragment(&catalog, "https://example.invalid/?token=secret").is_err()
    );
    let too_long = CommandCatalog::new(&[CommandSpec {
        name: "abcdefghijklmnopqrstuvwxyz012345",
        ..SPEC
    }])
    .unwrap();
    assert!(slack_slash_manifest_fragment(&too_long, "https://example.invalid/").is_err());
}

#[test]
fn thread_slash_like_text_remains_ordinary_message() {
    let bot = Slack::new("xoxb-test-token", SECRET, "T10", "A20").unwrap();
    let activity = json!({"type":"event_callback","event_id":"E123","api_app_id":"A20","team_id":"T10",
        "event":{"type":"message","text":"/reasoning high","channel":"C30","user":"U40","ts":"168000.0002","thread_ts":"168000.0001"}});
    let txt = activity.to_string();
    let Ingress::Message(message) = bot
        .event_at(TS, &hmac(txt.as_bytes()), txt.as_bytes(), NOW)
        .unwrap()
    else {
        panic!("expected ordinary message")
    };
    assert_eq!(message.text(), "/reasoning high");
    assert_eq!(message.context(), ChatContext::Thread("168000.0001"));
}
