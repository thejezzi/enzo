//! Opaque session tokens: only a SHA-256 hash is persisted; the plaintext
//! token is shown to the client exactly once at creation.

use crate::db::AuthDb;
use crate::error::AuthError;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

/// Cryptographically random opaque token (base64url, no padding).
pub fn generate_opaque_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Only this hash of a session token is stored.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Session {
    pub token_hash: String,
    pub user_id: String,
    pub expires_at: i64,
}

/// Create a session for `user_id`; returns the plaintext token (hand to the
/// client once) and the expiry (unix seconds).
pub fn create_session(db: &AuthDb, user_id: &str, ttl_seconds: i64) -> Result<(String, i64), AuthError> {
    let token = generate_opaque_token();
    let expires_at = chrono::Utc::now().timestamp() + ttl_seconds;
    db.conn.lock().unwrap().execute(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![hash_token(&token), user_id, expires_at],
    )?;
    Ok((token, expires_at))
}

/// Resolve a plaintext session token to its (non-expired) session, or None
/// for unknown/expired tokens.
pub fn find_valid_session(db: &AuthDb, token: &str) -> Result<Option<Session>, AuthError> {
    let conn = db.conn.lock().unwrap();
    let session = conn
        .query_row(
            "SELECT token_hash, user_id, expires_at FROM sessions WHERE token_hash = ?1",
            [hash_token(token)],
            |r| {
                Ok(Session {
                    token_hash: r.get(0)?,
                    user_id: r.get(1)?,
                    expires_at: r.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(session.filter(|s| s.expires_at > chrono::Utc::now().timestamp()))
}

pub fn delete_session(db: &AuthDb, token: &str) -> Result<(), AuthError> {
    db.conn
        .lock()
        .unwrap()
        .execute("DELETE FROM sessions WHERE token_hash = ?1", [hash_token(token)])?;
    Ok(())
}

pub fn purge_expired(db: &AuthDb) -> Result<usize, AuthError> {
    Ok(db
        .conn
        .lock()
        .unwrap()
        .execute("DELETE FROM sessions WHERE expires_at <= ?1", [chrono::Utc::now().timestamp()])?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Role;

    #[test]
    fn session_hash_roundtrip() {
        let db = AuthDb::open_in_memory().unwrap();
        let user = db.upsert_user_by_sub("sub-1", None, None, Role::Viewer).unwrap();

        let (token, expires_at) = create_session(&db, &user.id, 3600).unwrap();
        assert_ne!(token, hash_token(&token), "plaintext must not be persisted");

        // Stored value is the hash.
        let stored: String = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT token_hash FROM sessions WHERE user_id = ?1", [&user.id], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, hash_token(&token));

        let found = find_valid_session(&db, &token).unwrap().expect("valid session");
        assert_eq!(found.token_hash, stored);
        assert_eq!(found.user_id, user.id);
        assert!((found.expires_at - expires_at).abs() < 5);

        assert_eq!(find_valid_session(&db, "bogus").unwrap(), None);
    }

    #[test]
    fn expired_sessions_are_not_valid_and_purgeable() {
        let db = AuthDb::open_in_memory().unwrap();
        let user = db.upsert_user_by_sub("sub-1", None, None, Role::Viewer).unwrap();
        let (token, _) = create_session(&db, &user.id, -1).unwrap();
        assert_eq!(find_valid_session(&db, &token).unwrap(), None);
        assert_eq!(purge_expired(&db).unwrap(), 1);
        assert_eq!(purge_expired(&db).unwrap(), 0);
    }

    #[test]
    fn deleted_sessions_are_gone() {
        let db = AuthDb::open_in_memory().unwrap();
        let user = db.upsert_user_by_sub("sub-1", None, None, Role::Viewer).unwrap();
        let (token, _) = create_session(&db, &user.id, 3600).unwrap();
        delete_session(&db, &token).unwrap();
        assert_eq!(find_valid_session(&db, &token).unwrap(), None);
        // Deleting again is fine.
        delete_session(&db, &token).unwrap();
    }

    #[test]
    fn token_is_hex_sha256() {
        assert_eq!(hash_token("abc").len(), 64);
        assert_eq!(hash_token("abc"), hash_token("abc"));
        assert_ne!(hash_token("abc"), hash_token("abd"));
    }
}
