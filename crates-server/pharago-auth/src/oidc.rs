//! OIDC client: discovery, authorize-URL building (Authorization Code +
//! PKCE S256), token exchange, and ID-token validation.

use crate::discovery::{DiscoveryDoc, fetch_discovery};
use crate::error::AuthError;
use crate::idtoken::{IdClaims, JwksCache, TokenExpectations, validate_id_token};
use crate::pkce::challenge_s256;
use serde::Deserialize;

/// Turns a token-endpoint error response into a message that carries the
/// OAuth error (`error` / `error_description`) when the body is JSON, or the
/// raw body otherwise.
fn describe_oauth_error(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(error) = v["error"].as_str() {
            return match v["error_description"].as_str() {
                Some(desc) => format!("token endpoint returned {status}: {error}: {desc}"),
                None => format!("token endpoint returned {status}: {error}"),
            };
        }
    }
    let body = body.trim();
    if body.is_empty() {
        format!("token endpoint returned {status}")
    } else {
        format!("token endpoint returned {status}: {body}")
    }
}

#[derive(Debug, Clone)]
pub struct OidcClientConfig {
    pub issuer: String,
    pub client_id: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
}

/// OIDC relying-party client bound to one issuer + client. Fetches discovery
/// on construction and keeps the JWKS cache for ID-token validation.
pub struct OidcClient {
    http: reqwest::Client,
    issuer: String,
    client_id: String,
    scope: String,
    endpoints: DiscoveryDoc,
    jwks: JwksCache,
}

impl OidcClient {
    pub async fn new(http: reqwest::Client, config: OidcClientConfig) -> Result<Self, AuthError> {
        let endpoints = fetch_discovery(&http, &config.issuer).await?;
        let jwks = JwksCache::new(http.clone(), endpoints.jwks_uri.clone());
        Ok(Self {
            scope: {
                let mut s = config.scopes.clone();
                if !s.iter().any(|sc| sc == "openid") {
                    s.push("openid".to_string());
                }
                s.join(" ")
            },
            issuer: config.issuer,
            client_id: config.client_id,
            http,
            endpoints,
            jwks,
        })
    }

    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    pub fn jwks_cache(&self) -> &JwksCache {
        &self.jwks
    }

    /// Build the authorization redirect URL with PKCE S256
    /// (response_type=code, client_id, redirect_uri, scope, state, nonce).
    /// The `redirect_uri` is per-call so server callers can pass through what
    /// the login was started with (and reuse it for the code exchange).
    pub fn authorize_url(
        &self,
        redirect_uri: &str,
        state: &str,
        nonce: &str,
        code_verifier: &str,
    ) -> Result<String, AuthError> {
        let mut url = url::Url::parse(&self.endpoints.authorization_endpoint)
            .map_err(|e| AuthError::Discovery(format!("bad authorization_endpoint: {e}")))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code");
            q.append_pair("client_id", &self.client_id);
            q.append_pair("redirect_uri", redirect_uri);
            q.append_pair("scope", &self.scope);
            q.append_pair("state", state);
            q.append_pair("nonce", nonce);
            q.append_pair("code_challenge", &challenge_s256(code_verifier));
            q.append_pair("code_challenge_method", "S256");
        }
        Ok(url.to_string())
    }

    /// Exchange an authorization code (plus its PKCE verifier) for tokens at
    /// the token endpoint. A 4xx/5xx answer is reported with the OAuth error
    /// body (e.g. `invalid_grant`) so callers see why the exchange failed.
    pub async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<TokenResponse, AuthError> {
        let resp = self
            .http
            .post(&self.endpoints.token_endpoint)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("client_id", self.client_id.as_str()),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await?;
        let status = resp.status();
        if status.is_client_error() || status.is_server_error() {
            let body = resp.text().await.unwrap_or_default();
            return Err(AuthError::TokenExchange(describe_oauth_error(status, &body)));
        }
        Ok(resp.json().await?)
    }

    /// Validate an ID token issued by this client's provider: RS256 via
    /// JWKS, then iss / aud (this client) / exp / nonce checks.
    pub async fn validate_id_token(&self, token: &str, nonce: &str) -> Result<IdClaims, AuthError> {
        validate_id_token(
            &self.jwks,
            token,
            &TokenExpectations {
                issuer: self.issuer.clone(),
                audience: self.client_id.clone(),
                nonce: nonce.to_string(),
            },
        )
        .await
    }
}
