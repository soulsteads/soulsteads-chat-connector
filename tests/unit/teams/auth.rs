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
