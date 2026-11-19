//! OIDC discovery: fetch and hold the provider's well-known endpoints.

use crate::error::AuthError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryDoc {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
}

/// Fetch `{issuer}/.well-known/openid-configuration` and check that the
/// advertised issuer matches the requested one.
pub async fn fetch_discovery(
    http: &reqwest::Client,
    issuer: &str,
) -> Result<DiscoveryDoc, AuthError> {
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let doc: DiscoveryDoc = http.get(&url).send().await?.error_for_status()?.json().await?;
    if doc.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(AuthError::Discovery(format!(
            "issuer mismatch: requested {issuer}, provider advertises {}",
            doc.issuer
        )));
    }
    Ok(doc)
}
