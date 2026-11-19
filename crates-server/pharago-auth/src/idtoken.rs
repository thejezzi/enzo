//! RS256 ID-token validation against a cached JWKS, plus claim checks
//! (iss / aud / exp / nonce).

use crate::error::AuthError;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use num_bigint_dig::BigUint;
use rsa::RsaPublicKey;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::sha2::Sha256;
use rsa::signature::Verifier;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

/// Allow ~30s of clock skew when checking `exp`.
const EXP_LEEWAY_SECS: i64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Jwk {
    pub kty: String,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(default)]
    pub use_: Option<String>,
    pub n: String,
    pub e: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Jwks {
    pub keys: Vec<Jwk>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JwtHeader {
    pub alg: String,
    #[serde(default)]
    pub kid: Option<String>,
}

/// `aud` is a string or an array of strings in JWTs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub fn contains(&self, expected: &str) -> bool {
        match self {
            Audience::One(a) => a == expected,
            Audience::Many(a) => a.iter().any(|a| a == expected),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdClaims {
    pub iss: String,
    pub sub: String,
    pub aud: Audience,
    pub exp: i64,
    #[serde(default)]
    pub iat: Option<i64>,
    #[serde(default)]
    pub nonce: Option<String>,
}

/// What a freshly received ID token must claim.
#[derive(Debug, Clone)]
pub struct TokenExpectations {
    pub issuer: String,
    pub audience: String,
    pub nonce: String,
}

/// Fetches the JWKS once, then serves keys from cache; refreshes on an
/// unknown `kid` (rotation).
pub struct JwksCache {
    http: reqwest::Client,
    jwks_uri: String,
    keys: AsyncMutex<Option<Jwks>>,
}

impl JwksCache {
    pub fn new(http: reqwest::Client, jwks_uri: impl Into<String>) -> Self {
        Self { http, jwks_uri: jwks_uri.into(), keys: AsyncMutex::new(None) }
    }

    async fn fetch(&self) -> Result<Jwks, AuthError> {
        let jwks: Jwks = self.http.get(&self.jwks_uri).send().await?.error_for_status()?.json().await?;
        Ok(jwks)
    }

    /// Look up the signing key for `kid`, fetching/refreshing the JWKS as
    /// needed (exactly one refresh attempt on a miss).
    pub async fn verifying_jwk(&self, kid: &str) -> Result<Jwk, AuthError> {
        let mut cached = self.keys.lock().await;
        if let Some(k) = cached
            .as_ref()
            .and_then(|jwks| jwks.keys.iter().find(|k| k.kid.as_deref() == Some(kid)))
        {
            return Ok(k.clone());
        }
        let fresh = self.fetch().await?;
        let found = fresh
            .keys
            .iter()
            .find(|k| k.kid.as_deref() == Some(kid))
            .cloned();
        *cached = Some(fresh);
        found.ok_or_else(|| AuthError::UnknownKid(kid.to_string()))
    }
}

impl Jwk {
    pub fn rsa_public_key(&self) -> Result<RsaPublicKey, AuthError> {
        let n = URL_SAFE_NO_PAD
            .decode(self.n.trim_end_matches('='))
            .map_err(|e| AuthError::Key(format!("bad JWK modulus: {e}")))?;
        let e = URL_SAFE_NO_PAD
            .decode(self.e.trim_end_matches('='))
            .map_err(|e| AuthError::Key(format!("bad JWK exponent: {e}")))?;
        RsaPublicKey::new(BigUint::from_bytes_be(&n), BigUint::from_bytes_be(&e))
            .map_err(|err| AuthError::Key(format!("bad RSA public key: {err}")))
    }
}

/// Split a compact JWT into (header, payload bytes, signing input, signature).
fn split_token(token: &str) -> Result<(JwtHeader, Vec<u8>, String, Vec<u8>), AuthError> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(AuthError::MalformedToken("expected 3 dot-separated segments".into()));
    };
    let header: JwtHeader = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(h)
            .map_err(|e| AuthError::MalformedToken(format!("bad header: {e}")))?,
    )?;
    let payload = URL_SAFE_NO_PAD
        .decode(p)
        .map_err(|e| AuthError::MalformedToken(format!("bad payload: {e}")))?;
    let signature = URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|e| AuthError::MalformedToken(format!("bad signature: {e}")))?;
    Ok((header, payload, format!("{h}.{p}"), signature))
}

/// Verify signature (RS256, kid-matched key from `jwks`) and claims
/// (iss / aud / exp / nonce); returns the validated claims.
pub async fn validate_id_token(
    jwks: &JwksCache,
    token: &str,
    expected: &TokenExpectations,
) -> Result<IdClaims, AuthError> {
    let (header, payload, signing_input, signature) = split_token(token)?;
    if header.alg != "RS256" {
        return Err(AuthError::UnsupportedAlgorithm(header.alg));
    }
    let kid = header.kid.clone().unwrap_or_default();
    let jwk = jwks.verifying_jwk(&kid).await?;
    if jwk.alg.as_deref().is_some_and(|a| a != "RS256") {
        return Err(AuthError::UnsupportedAlgorithm(jwk.alg.unwrap()));
    }
    let sig = Signature::try_from(signature.as_slice())
        .map_err(|e| AuthError::MalformedToken(format!("bad signature encoding: {e}")))?;
    VerifyingKey::<Sha256>::new(jwk.rsa_public_key()?)
        .verify(signing_input.as_bytes(), &sig)
        .map_err(|_| AuthError::InvalidSignature)?;

    let claims: IdClaims = serde_json::from_slice(&payload)?;

    if claims.iss.trim_end_matches('/') != expected.issuer.trim_end_matches('/') {
        return Err(AuthError::ClaimMismatch(format!(
            "iss: expected {}, got {}",
            expected.issuer, claims.iss
        )));
    }
    if !claims.aud.contains(&expected.audience) {
        return Err(AuthError::ClaimMismatch(format!(
            "aud: expected {} to be present",
            expected.audience
        )));
    }
    let now = chrono::Utc::now().timestamp();
    if claims.exp <= now - EXP_LEEWAY_SECS {
        return Err(AuthError::Expired);
    }
    if claims.nonce.as_deref() != Some(expected.nonce.as_str()) {
        return Err(AuthError::ClaimMismatch("nonce: no match".into()));
    }
    Ok(claims)
}
