//! Public-cloud Microsoft Bot Connector authentication for the msteams channel.
//! The transport must fetch these exact URLs over HTTPS without redirects and
//! must separately restrict every outbound destination to configured Teams URLs.
use crate::Error;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const METADATA_URL: &str =
    "https://login.botframework.com/v1/.well-known/openidconfiguration";
pub(crate) const JWKS_URL: &str = "https://login.botframework.com/v1/.well-known/keys";
const ISSUER: &str = "https://api.botframework.com";
const CHANNEL: &str = "msteams";
const ALG: &str = "RS256";
const CLOCK_SKEW: u64 = 300;
const CACHE_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_KEYS: usize = 512;
const MAX_DOCUMENT: usize = 2 * 1024 * 1024;
const MAX_TOKEN: usize = 16 * 1024;

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
    id_token_signing_alg_values_supported: Vec<String>,
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: String,
    kty: String,
    #[serde(rename = "use")]
    usage: Option<String>,
    alg: Option<String>,
    n: Option<String>,
    e: Option<String>,
    #[serde(default)]
    endorsements: Vec<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    // No extension can relax decisions or supply key material/URLs. Present
    // extensions below are rejected, and no header controls a fetch.
    #[serde(default)]
    crit: Option<serde_json::Value>,
    #[serde(default)]
    jku: Option<serde_json::Value>,
    #[serde(default)]
    jwk: Option<serde_json::Value>,
    #[serde(default)]
    x5u: Option<serde_json::Value>,
    #[serde(default)]
    b64: Option<bool>,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: String,
    nbf: u64,
    exp: u64,
    serviceurl: String,
}

pub struct TeamsSigningKeys {
    loaded: Instant,
    keys: BTreeMap<String, RsaPublicKeyComponents<Vec<u8>>>,
}

impl TeamsSigningKeys {
    /// Fetch/refresh the current public-cloud Bot Connector signing keys from
    /// Microsoft's fixed HTTPS discovery and key URLs. Refresh before expiry;
    /// an unknown or expired cache fails closed.
    pub async fn fetch() -> Result<Self, Error> {
        let client = crate::http::client(Duration::from_secs(12))?;
        async fn bounded(client: &reqwest::Client, url: &'static str) -> Result<Vec<u8>, Error> {
            let mut response = crate::http::checked(client.get(url)).await?;
            if response
                .content_length()
                .is_some_and(|size| size > MAX_DOCUMENT as u64)
            {
                return Err(Error::Payload);
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
                if chunk.len() > MAX_DOCUMENT - bytes.len() {
                    return Err(Error::Payload);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
        let metadata = bounded(&client, METADATA_URL).await?;
        let keys = bounded(&client, JWKS_URL).await?;
        Self::from_provider_documents(&metadata, &keys)
    }

    /// Use only documents retrieved from the pinned Microsoft Connector
    /// discovery and key endpoints. Never use caller or Activity-supplied keys.
    pub(crate) fn from_provider_documents(metadata: &[u8], jwks: &[u8]) -> Result<Self, Error> {
        if metadata.len() > MAX_DOCUMENT || jwks.len() > MAX_DOCUMENT {
            return Err(Error::Authentication);
        }
        let metadata: Discovery = decode_json(metadata)?;
        if metadata.issuer != ISSUER
            || metadata.jwks_uri != JWKS_URL
            || !metadata
                .id_token_signing_alg_values_supported
                .iter()
                .any(|algorithm| algorithm == ALG)
        {
            return Err(Error::Authentication);
        }
        let jwks: KeySet = decode_json(jwks)?;
        if !(1..=MAX_KEYS).contains(&jwks.keys.len()) {
            return Err(Error::Authentication);
        }
        let mut ids = BTreeSet::new();
        let mut keys = BTreeMap::new();
        for key in jwks.keys {
            if !valid_id(&key.kid) || !ids.insert(key.kid.clone()) {
                return Err(Error::Authentication);
            }
            if key.kty != "RSA"
                || key.usage.as_deref() != Some("sig")
                || key.alg.as_deref().is_some_and(|algorithm| algorithm != ALG)
                || !key.endorsements.iter().any(|channel| channel == CHANNEL)
            {
                continue;
            }
            let n = decode_b64(key.n.as_deref().ok_or(Error::Authentication)?)?;
            let e = decode_b64(key.e.as_deref().ok_or(Error::Authentication)?)?;
            if !(256..=1024).contains(&n.len()) || !(1..=8).contains(&e.len()) {
                return Err(Error::Authentication);
            }
            keys.insert(key.kid, RsaPublicKeyComponents { n, e });
        }
        if keys.is_empty() {
            return Err(Error::Authentication);
        }
        Ok(Self {
            loaded: Instant::now(),
            keys,
        })
    }

    /// Verify a Bot Connector request for one configured app and msteams
    /// Activity. Authenticated service URL text is not an outbound allowlist.
    pub(crate) fn verify(
        &self,
        authorization: &str,
        app_id: &str,
        activity_channel: &str,
        activity_service_url: &str,
    ) -> Result<(), Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Authentication)?
            .as_secs();
        self.verify_at(
            authorization,
            app_id,
            activity_channel,
            activity_service_url,
            now,
        )
    }

    fn verify_at(
        &self,
        authorization: &str,
        app_id: &str,
        activity_channel: &str,
        activity_service_url: &str,
        now: u64,
    ) -> Result<(), Error> {
        if self.loaded.elapsed() >= CACHE_LIFETIME
            || activity_channel != CHANNEL
            || app_id.is_empty()
            || app_id.len() > 128
            || activity_service_url.is_empty()
            || activity_service_url.len() > 4096
            || authorization.len() > MAX_TOKEN + 7
        {
            return Err(Error::Authentication);
        }
        let (scheme, token) = authorization.split_once(' ').ok_or(Error::Authentication)?;
        if !scheme.eq_ignore_ascii_case("bearer")
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(Error::Authentication);
        }
        let (message, signature) = token.rsplit_once('.').ok_or(Error::Authentication)?;
        let (header, claims) = message.split_once('.').ok_or(Error::Authentication)?;
        let header: Header = decode_json(&decode_b64(header)?)?;
        if header.alg != ALG
            || !valid_id(&header.kid)
            || header.crit.is_some()
            || header.jku.is_some()
            || header.jwk.is_some()
            || header.x5u.is_some()
            || header.b64 == Some(false)
        {
            return Err(Error::Authentication);
        }
        let key = self.keys.get(&header.kid).ok_or(Error::Authentication)?;
        key.verify(
            &RSA_PKCS1_2048_8192_SHA256,
            message.as_bytes(),
            &decode_b64(signature)?,
        )
        .map_err(|_| Error::Authentication)?;
        let claims: Claims = decode_json(&decode_b64(claims)?)?;
        if claims.iss != ISSUER
            || claims.aud != app_id
            || claims.serviceurl != activity_service_url
            || claims.exp <= claims.nbf
            || now >= claims.exp.saturating_add(CLOCK_SKEW)
            || now.saturating_add(CLOCK_SKEW) < claims.nbf
        {
            return Err(Error::Authentication);
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

fn decode_b64(token: &str) -> Result<Vec<u8>, Error> {
    URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Authentication)
}

fn decode_json<'de, T: Deserialize<'de>>(body: &'de [u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|_| Error::Authentication)
}

#[cfg(test)]
mod tests {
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
}
