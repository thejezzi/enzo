//! End-to-end OIDC flow tests against the in-process test provider
//! (pharago-test-oidc). No network beyond localhost.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pharago_auth::{
    AuthError, OidcClient, OidcClientConfig, TokenExpectations, challenge_s256, fetch_discovery,
    generate_verifier, validate_id_token,
};
use pharago_test_oidc::spawn_test_provider;
use reqwest::redirect::Policy;
use url::Url;

/// redirect_uri used by every test; the provider echoes it back.
const REDIRECT_URI: &str = "http://127.0.0.1:9090/callback";

fn http_client_no_redirect() -> reqwest::Client {
    reqwest::Client::builder().redirect(Policy::none()).build().unwrap()
}

fn client_config(issuer: &str, client_id: &str) -> OidcClientConfig {
    OidcClientConfig {
        issuer: issuer.to_string(),
        client_id: client_id.to_string(),
        scopes: vec!["openid".into(), "email".into()],
    }
}

/// Simulate the browser: GET the authorize URL without following redirects
/// and pull `code` + `state` out of the Location header.
async fn follow_authorize(http: &reqwest::Client, authorize_url: &str) -> (String, String) {
    let resp = http.get(authorize_url).send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::FOUND);
    let location = resp.headers()["location"].to_str().unwrap().to_string();
    let url = Url::parse(&location).unwrap();
    let get =
        |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.to_string()).unwrap();
    (get("code"), get("state"))
}

#[tokio::test]
async fn happy_path_discovery_authorize_exchange_validate() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();

    // Discovery agrees with the provider.
    let doc = fetch_discovery(&http, &provider.issuer).await.unwrap();
    assert!(doc.authorization_endpoint.ends_with("/authorize"));
    assert!(doc.jwks_uri.ends_with("/jwks.json"));

    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let (verifier, state, nonce) = (generate_verifier(), "s3cr3t-state", "n0nce-123");
    let authorize_url = client.authorize_url(REDIRECT_URI, state, nonce, &verifier).unwrap();
    let url = Url::parse(&authorize_url).unwrap();
    let pairs: Vec<(String, String)> =
        url.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    for (k, v) in &pairs {
        match k.as_str() {
            "response_type" => assert_eq!(v, "code"),
            "client_id" => assert_eq!(v, "test-client"),
            "code_challenge_method" => assert_eq!(v, "S256"),
            "state" => assert_eq!(v, "s3cr3t-state"),
            "nonce" => assert_eq!(v, "n0nce-123"),
            _ => {}
        }
    }
    assert!(pairs.iter().any(|(k, v)| k == "code_challenge" && *v == challenge_s256(&verifier)));

    let (code, returned_state) = follow_authorize(&http, &authorize_url).await;
    assert_eq!(returned_state, state);
    assert!(!code.is_empty());

    // Token exchange with the correct verifier succeeds.
    let tokens = client.exchange_code(&code, REDIRECT_URI, &verifier).await.unwrap();
    let id_token = tokens.id_token.expect("provider issues id_token");
    assert_eq!(id_token.split('.').count(), 3);

    let claims = client.validate_id_token(&id_token, nonce).await.unwrap();
    assert_eq!(claims.sub, pharago_test_oidc::TEST_SUB);
    assert_eq!(claims.iss, provider.issuer);
    assert!(claims.aud.contains("test-client"));
}

#[tokio::test]
async fn tampered_signature_is_rejected() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let verifier = generate_verifier();
    let authorize_url = client.authorize_url(REDIRECT_URI, "st", "no", &verifier).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;
    let tokens = client.exchange_code(&code, REDIRECT_URI, &verifier).await.unwrap();
    let id_token = tokens.id_token.unwrap();

    // Flip a character in the signature segment.
    let mut parts: Vec<String> = id_token.split('.').map(str::to_string).collect();
    let sig = parts.pop().unwrap();
    let flipped = match sig.strip_prefix('A') {
        Some(rest) => format!("B{rest}"),
        None => format!("A{sig}"),
    };
    parts.push(flipped);
    let tampered = parts.join(".");

    let err = client.validate_id_token(&tampered, "no").await.unwrap_err();
    assert!(matches!(err, AuthError::InvalidSignature), "got: {err:?}");
}

#[tokio::test]
async fn wrong_issuer_is_rejected() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let verifier = generate_verifier();
    let authorize_url = client.authorize_url(REDIRECT_URI, "st", "no", &verifier).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;
    let id_token =
        client.exchange_code(&code, REDIRECT_URI, &verifier).await.unwrap().id_token.unwrap();

    let err = validate_id_token(
        client.jwks_cache(),
        &id_token,
        &TokenExpectations {
            issuer: "https://evil.example".to_string(),
            audience: "test-client".to_string(),
            nonce: "no".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AuthError::ClaimMismatch(_)), "got: {err:?}");
}

#[tokio::test]
async fn expired_token_is_rejected() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let verifier = generate_verifier();
    let authorize_url = client.authorize_url(REDIRECT_URI, "st", "no", &verifier).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;

    // Mint an already-expired ID token via the provider's TEST-ONLY
    // pharago_test_exp form field (manual token request on purpose).
    let expired = (chrono::Utc::now().timestamp() - 3600).to_string();
    let resp = http
        .post(format!("{}/token", provider.issuer))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", "test-client"),
            ("code_verifier", verifier.as_str()),
            ("pharago_test_exp", expired.as_str()),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let id_token: String =
        resp.json::<serde_json::Value>().await.unwrap()["id_token"].as_str().unwrap().to_string();

    let err = client.validate_id_token(&id_token, "no").await.unwrap_err();
    assert!(matches!(err, AuthError::Expired), "got: {err:?}");
}

#[tokio::test]
async fn wrong_audience_is_rejected() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    // Token is minted for "other-client" but validated expecting "test-client".
    let issuer_client =
        OidcClient::new(http.clone(), client_config(&provider.issuer, "other-client"))
            .await
            .unwrap();
    let validator = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let verifier = generate_verifier();
    let authorize_url = issuer_client.authorize_url(REDIRECT_URI, "st", "no", &verifier).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;
    let id_token = issuer_client
        .exchange_code(&code, REDIRECT_URI, &verifier)
        .await
        .unwrap()
        .id_token
        .unwrap();

    let err = validator.validate_id_token(&id_token, "no").await.unwrap_err();
    assert!(matches!(err, AuthError::ClaimMismatch(_)), "got: {err:?}");
}

#[tokio::test]
async fn wrong_nonce_is_rejected_and_verifier_must_match() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let verifier = generate_verifier();
    let authorize_url =
        client.authorize_url(REDIRECT_URI, "st", "expected-nonce", &verifier).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;
    let id_token =
        client.exchange_code(&code, REDIRECT_URI, &verifier).await.unwrap().id_token.unwrap();

    let err = client.validate_id_token(&id_token, "other-nonce").await.unwrap_err();
    assert!(matches!(err, AuthError::ClaimMismatch(_)), "got: {err:?}");

    // The same code cannot be replayed (single use); the error carries the
    // provider's OAuth error body.
    let err = client.exchange_code(&code, REDIRECT_URI, &verifier).await.unwrap_err();
    assert!(err.to_string().contains("invalid_grant"), "got: {err}");
}

#[tokio::test]
async fn bad_code_verifier_fails_token_exchange() {
    let provider = spawn_test_provider().await;
    let http = http_client_no_redirect();
    let client = OidcClient::new(http.clone(), client_config(&provider.issuer, "test-client"))
        .await
        .unwrap();

    let authorize_url =
        client.authorize_url(REDIRECT_URI, "st", "no", &generate_verifier()).unwrap();
    let (code, _) = follow_authorize(&http, &authorize_url).await;

    // base64url of 32 zero bytes is in the verifier alphabet but wrong here.
    let wrong = URL_SAFE_NO_PAD.encode([0u8; 32]);
    let result = client.exchange_code(&code, REDIRECT_URI, &wrong).await;
    assert!(result.is_err(), "exchange with wrong verifier must fail");
}
