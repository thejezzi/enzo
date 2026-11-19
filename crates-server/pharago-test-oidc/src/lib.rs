//! Minimal local OIDC provider (Authorization Code + PKCE S256, RS256) for
//! pharago end-to-end auth tests. Implicitly authorizes a single fixed test
//! user. TEST-ONLY: no real users, no TLS, no persistence, and the token
//! endpoint honors a `pharago_test_exp` form field to override the ID-token
//! `exp` (used to test expiry handling).

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use rsa::RsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::sha2::Sha256;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

pub const TEST_SUB: &str = "test-user";
pub const TEST_EMAIL: &str = "test-user@example.local";
pub const TEST_NAME: &str = "Test User";
pub const KID: &str = "test-key-1";
pub const DEFAULT_CLIENT_ID: &str = "test-client";
const TOKEN_TTL_SECS: i64 = 3600;

struct Inner {
    issuer: String,
    key: RsaPrivateKey,
    codes: Mutex<HashMap<String, StoredCode>>,
}

#[derive(Clone)]
struct AppState(Arc<Inner>);

struct StoredCode {
    client_id: String,
    nonce: String,
    code_challenge: String,
}

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn random_code() -> String {
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b64url(&b)
}

fn sign_rs256(signing: &SigningKey<Sha256>, signing_input: &str) -> String {
    b64url(&signing.sign(signing_input.as_bytes()).to_bytes())
}

fn make_id_token(state: &AppState, aud: &str, nonce: &str, exp: i64) -> String {
    let signing = SigningKey::<Sha256>::new(state.0.key.clone());
    let iat = chrono::Utc::now().timestamp();
    let header = b64url(json!({"alg": "RS256", "typ": "JWT", "kid": KID}).to_string().as_bytes());
    let claims = b64url(
        json!({
            "iss": state.0.issuer,
            "sub": TEST_SUB,
            "aud": aud,
            "iat": iat,
            "exp": exp,
            "email": TEST_EMAIL,
            "name": TEST_NAME,
            "nonce": nonce,
        })
        .to_string()
        .as_bytes(),
    );
    let signing_input = format!("{header}.{claims}");
    format!("{signing_input}.{}", sign_rs256(&signing, &signing_input))
}

async fn discovery(State(state): State<AppState>) -> impl IntoResponse {
    axum::Json(json!({
        "issuer": state.0.issuer,
        "authorization_endpoint": format!("{}/authorize", state.0.issuer),
        "token_endpoint": format!("{}/token", state.0.issuer),
        "jwks_uri": format!("{}/jwks.json", state.0.issuer),
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": ["S256"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "subject_types_supported": ["public"],
    }))
}

async fn jwks(State(state): State<AppState>) -> impl IntoResponse {
    let key = &state.0.key;
    axum::Json(json!({
        "keys": [{
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": KID,
            "n": b64url(&key.n().to_bytes_be()),
            "e": b64url(&key.e().to_bytes_be()),
        }]
    }))
}

#[derive(serde::Deserialize)]
struct AuthorizeQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    state: String,
    nonce: String,
    code_challenge: String,
    code_challenge_method: String,
}

/// Implicitly authorizes the fixed test user: stores the code and redirects
/// back to `redirect_uri?code=..&state=..`.
async fn authorize(State(state): State<AppState>, Query(q): Query<AuthorizeQuery>) -> impl IntoResponse {
    if q.response_type != "code" || q.code_challenge_method != "S256" {
        return (StatusCode::BAD_REQUEST, "unsupported response_type or code_challenge_method").into_response();
    }
    let code = random_code();
    state.0.codes.lock().unwrap().insert(
        code.clone(),
        StoredCode {
            client_id: q.client_id,
            nonce: q.nonce,
            code_challenge: q.code_challenge,
        },
    );
    let sep = if q.redirect_uri.contains('?') { '&' } else { '?' };
    let location = format!("{}{}code={}&state={}", q.redirect_uri, sep, code, q.state);
    (StatusCode::FOUND, [(header::LOCATION, location)]).into_response()
}

async fn token(
    State(state): State<AppState>,
    form: axum::extract::Form<HashMap<String, String>>,
) -> impl IntoResponse {
    let get = |k: &str| form.get(k).map(|s| s.as_str()).unwrap_or("");
    if get("grant_type") != "authorization_code" {
        return (StatusCode::BAD_REQUEST, "unsupported grant_type").into_response();
    }
    // TEST-ONLY hook: lets tests mint already-expired tokens.
    let exp_override = form.get("pharago_test_exp").and_then(|v| v.parse::<i64>().ok());

    if get("code").is_empty() {
        return (StatusCode::BAD_REQUEST, "invalid_grant").into_response();
    }
    let record = state.0.codes.lock().unwrap().remove(get("code"));
    let Some(record) = record else {
        return (StatusCode::BAD_REQUEST, "invalid_grant").into_response();
    };
    if record.client_id != get("client_id") {
        return (StatusCode::BAD_REQUEST, "client mismatch").into_response();
    }
    if crate::challenge_s256(get("code_verifier")) != record.code_challenge {
        return (StatusCode::BAD_REQUEST, "pkce verification failed").into_response();
    }

    let exp = exp_override.unwrap_or_else(|| chrono::Utc::now().timestamp() + TOKEN_TTL_SECS);
    let id_token = make_id_token(&state, &record.client_id, &record.nonce, exp);
    axum::Json(json!({
        "access_token": random_code(),
        "token_type": "Bearer",
        "expires_in": TOKEN_TTL_SECS,
        "id_token": id_token,
    }))
    .into_response()
}

/// S256 code challenge, shared with pharago-auth's expectations.
pub fn challenge_s256(verifier: &str) -> String {
    use sha2::Digest;
    b64url(Sha256::digest(verifier.as_bytes()).as_slice())
}

pub fn router(issuer: &str) -> Router {
    let mut rng = rand::thread_rng();
    let key = RsaPrivateKey::new(&mut rng, 2048).expect("RSA keygen");
    Router::new()
        .route("/.well-known/openid-configuration", axum::routing::get(discovery))
        .route("/authorize", axum::routing::get(authorize))
        .route("/token", axum::routing::post(token))
        .route("/jwks.json", axum::routing::get(jwks))
        .with_state(AppState(Arc::new(Inner {
            issuer: issuer.trim_end_matches('/').to_string(),
            key,
            codes: Mutex::new(HashMap::new()),
        })))
}

/// A spawned in-process provider instance (ephemeral port).
pub struct TestProvider {
    pub issuer: String,
    pub addr: std::net::SocketAddr,
}

/// Start a test provider on 127.0.0.1:0; the task is detached for the
/// process lifetime (tests are short-lived).
pub async fn spawn_test_provider() -> TestProvider {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let issuer = format!("http://{addr}");
    let issuer_clone = issuer.clone();
    tokio::spawn(async move {
        axum::serve(listener, router(&issuer_clone)).await.expect("serve test provider");
    });
    TestProvider { issuer, addr }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_and_full_code_flow_work_locally() {
        let provider = spawn_test_provider().await;
        let http = reqwest::Client::new();

        let doc: serde_json::Value = http
            .get(format!("{}/.well-known/openid-configuration", provider.issuer))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(doc["issuer"], provider.issuer);
        assert_eq!(doc["token_endpoint"], format!("{}/token", provider.issuer));

        let jwks: serde_json::Value = http
            .get(format!("{}/jwks.json", provider.issuer))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(jwks["keys"][0]["kty"], "RSA");
        assert_eq!(jwks["keys"][0]["kid"], KID);

        // Full code flow: authorize -> redirect -> token with matching verifier.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let authz = format!(
            "{}/authorize?response_type=code&client_id=test-client&redirect_uri=http%3A%2F%2F127.0.0.1%3A9090%2Fcb&state=xyz&nonce=n1&code_challenge={}&code_challenge_method=S256",
            provider.issuer,
            challenge_s256(verifier)
        );
        let resp = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
            .get(&authz)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 302);
        let location = resp.headers()["location"].to_str().unwrap().to_string();
        assert!(location.starts_with("http://127.0.0.1:9090/cb?"));
        assert!(location.ends_with("state=xyz"));
        let code = location
            .split("code=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .unwrap()
            .to_string();

        let tokens: serde_json::Value = http
            .post(format!("{}/token", provider.issuer))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", "http://127.0.0.1:9090/cb"),
                ("client_id", "test-client"),
                ("code_verifier", verifier),
            ])
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tokens["token_type"], "Bearer");
        let id_token = tokens["id_token"].as_str().unwrap();
        assert_eq!(id_token.split('.').count(), 3);

        // Wrong verifier must be rejected.
        let resp = http
            .post(format!("{}/token", provider.issuer))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", "http://127.0.0.1:9090/cb"),
                ("client_id", "test-client"),
                ("code_verifier", "wrong-verifier-wrong-verifier-wrong-ve"),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "replayed code must fail");
    }
}
