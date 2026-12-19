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
#[path = "../../tests/unit/teams/auth.rs"]
mod tests;
