use thiserror::Error;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("discovery failed: {0}")]
    Discovery(String),
    #[error("malformed token: {0}")]
    MalformedToken(String),
    #[error("unsupported token algorithm: {0}")]
    UnsupportedAlgorithm(String),
    #[error("unknown key id (kid): {0}")]
    UnknownKid(String),
    #[error("invalid token signature")]
    InvalidSignature,
    #[error("token claim mismatch: {0}")]
    ClaimMismatch(String),
    #[error("token expired")]
    Expired,
    #[error("key error: {0}")]
    Key(String),
    #[error("token exchange failed: {0}")]
    TokenExchange(String),
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
}
