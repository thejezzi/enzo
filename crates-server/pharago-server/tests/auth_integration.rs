//! End-to-end auth wiring tests: a real in-process test-oidc provider plus a
//! real router (session middleware, login flow, JIT provisioning, roles,
//! workspaces). Users and sessions that the flow itself does not create are
//! seeded directly into the shared in-memory AuthDb.

use std::time::Duration;

use axum::Router;
use execution_core::{ExecutionRequest, HttpRequestSpec};
use futures_util::StreamExt;
use pharago_auth::{AuthDb, Role, create_session};
use pharago_server::{AuthConfig, AuthDbSource};
use pharago_test_oidc::{TEST_EMAIL, TEST_SUB, TestProvider, spawn_test_provider};
use reqwest::redirect::Policy;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;
use url::Url;

const REDIRECT_URI: &str = "http://127.0.0.1:1/callback";

async fn spawn_app(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// Admin-seeded router: one system admin user + session token, OIDC pointed
/// at a fresh test provider. Returns (base_url, admin_token, provider).
async fn spawn_authed_app() -> (String, String, TestProvider) {
    let db = AuthDb::open_in_memory().unwrap();
    let admin = db
        .upsert_user_by_sub("admin-sub", Some("admin@example.local"), None, Role::Runner)
        .unwrap();
    db.set_user_role(&admin.id, Role::Admin).unwrap();
    let (admin_token, _) = create_session(&db, &admin.id, 3600).unwrap();

    let provider = spawn_test_provider().await;
    let app = pharago_server::router_with_auth(AuthConfig {
        enabled: true,
        db: AuthDbSource::Existing(db),
        issuer: Some(provider.issuer.clone()),
        client_id: "test-client".to_string(),
        scopes: vec!["openid".into(), "email".into(), "profile".into()],
        admin_subs: vec![],
        admin_emails: vec![],
    })
    .await;
    let base = spawn_app(app).await;
    (base, admin_token, provider)
}

fn http_no_redirect() -> reqwest::Client {
    reqwest::Client::builder().redirect(Policy::none()).build().unwrap()
}

/// Full browser-style login: /auth/login → provider /authorize (no redirect
/// follow) → /auth/callback. Returns (token, user object).
async fn login_test_user(base: &str, provider: &TestProvider) -> (String, Value) {
    let http = http_no_redirect();

    let login: Value = http
        .get(format!("{base}/auth/login?redirect_uri={REDIRECT_URI}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let state = login["state"].as_str().unwrap().to_string();
    let authorize_url = login["authorize_url"].as_str().unwrap();
    assert!(authorize_url.starts_with(&provider.issuer), "authorize_url: {authorize_url}");

    // Simulate the browser: the provider 302s back with code + state.
    let resp = http.get(authorize_url).send().await.unwrap();
    assert_eq!(resp.status(), 302);
    let location = resp.headers()["location"].to_str().unwrap();
    let url = Url::parse(location).unwrap();
    let get =
        |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.to_string()).unwrap();
    assert_eq!(get("state"), state);
    let (code, state) = (get("code"), get("state"));

    let resp =
        http.get(format!("{base}/auth/callback?code={code}&state={state}")).send().await.unwrap();
    // Cookie contract: the callback sets the session cookie for browser-WS.
    let cookie = resp.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(cookie.starts_with("pharago_token="), "set-cookie: {cookie}");
    assert!(cookie.contains("HttpOnly") && cookie.contains("Path=/"), "set-cookie: {cookie}");
    assert!(cookie.contains("SameSite=Lax"), "set-cookie: {cookie}");

    let callback: Value = resp.json().await.unwrap();
    let token = callback["token"].as_str().unwrap().to_string();
    assert!(!token.is_empty());
    assert_eq!(callback["user"]["email"], TEST_EMAIL);
    (token, callback["user"].clone())
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// Seeds a user with the given role and a session token.
fn seeded_token(db: &AuthDb, sub: &str, email: &str, role: Role) -> String {
    let user = db.upsert_user_by_sub(sub, Some(email), None, Role::Viewer).unwrap();
    db.set_user_role(&user.id, role).unwrap();
    create_session(db, &user.id, 3600).unwrap().0
}

#[tokio::test]
async fn no_token_is_rejected_on_protected_routes() {
    let (base, _admin_token, _provider) = spawn_authed_app().await;
    let client = reqwest::Client::new();

    let resp = client.post(format!("{base}/execute")).send().await.unwrap();
    assert_eq!(resp.status(), 401);

    let resp = client.get(format!("{base}/users")).send().await.unwrap();
    assert_eq!(resp.status(), 401);

    // Bogus token too.
    let resp = client
        .get(format!("{base}/users"))
        .header("Authorization", "Bearer not-a-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn full_login_flow_yields_working_session_and_me() {
    let (base, _admin_token, provider) = spawn_authed_app().await;
    let (token, user) = login_test_user(&base, &provider).await;

    let me: Value = reqwest::Client::new()
        .get(format!("{base}/auth/me"))
        .header("Authorization", bearer(&token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["id"], user["id"]);
    assert_eq!(me["email"], TEST_EMAIL);
    assert_eq!(me["role"], "runner");
    assert!(me["expires_at"].as_i64().is_some());

    // Cookie fallback works too (browser WebSocket clients).
    let resp = reqwest::Client::new()
        .get(format!("{base}/auth/me"))
        .header("Cookie", format!("pharago_token={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // Logout invalidates the session.
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{base}/auth/logout"))
        .header("Authorization", bearer(&token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
    let resp = client
        .get(format!("{base}/auth/me"))
        .header("Authorization", bearer(&token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "session is gone after logout");
}

#[tokio::test]
async fn bad_state_and_code_replay_are_rejected() {
    let (base, _admin_token, provider) = spawn_authed_app().await;
    let http = http_no_redirect();

    // Unknown state.
    let resp =
        http.get(format!("{base}/auth/callback?code=x&state=does-not-exist")).send().await.unwrap();
    assert_eq!(resp.status(), 400);

    // Start a real login, get a code, then exchange it twice.
    let login: Value = http
        .get(format!("{base}/auth/login?redirect_uri={REDIRECT_URI}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let state = login["state"].as_str().unwrap();
    let resp = http.get(login["authorize_url"].as_str().unwrap()).send().await.unwrap();
    let location = resp.headers()["location"].to_str().unwrap();
    let url = Url::parse(location).unwrap();
    let code = url.query_pairs().find(|(k, _)| k == "code").map(|(_, v)| v.to_string()).unwrap();

    let first =
        http.get(format!("{base}/auth/callback?code={code}&state={state}")).send().await.unwrap();
    assert_eq!(first.status(), 200);

    // State is single-use: the exact same callback again must fail.
    let replay =
        http.get(format!("{base}/auth/callback?code={code}&state={state}")).send().await.unwrap();
    assert_eq!(replay.status(), 400, "state/code replay must be rejected");
}

#[tokio::test]
async fn jit_provisioned_user_appears_in_users_with_runner_role() {
    let (base, admin_token, provider) = spawn_authed_app().await;
    let (_, user) = login_test_user(&base, &provider).await;

    let users: Value = reqwest::Client::new()
        .get(format!("{base}/users"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jit = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["sub"] == TEST_SUB)
        .expect("JIT-provisioned user listed in /users");
    assert_eq!(jit["id"], user["id"]);
    assert_eq!(jit["role"], "runner");
    assert_eq!(jit["email"], TEST_EMAIL);
}

#[tokio::test]
async fn non_admin_cannot_manage_users_but_admin_can() {
    let db = AuthDb::open_in_memory().unwrap();
    let runner_token = seeded_token(&db, "run-sub", "run@example.local", Role::Runner);
    let admin_token = seeded_token(&db, "admin-sub", "admin@example.local", Role::Admin);
    let victim = db.upsert_user_by_sub("v", Some("v@example.local"), None, Role::Viewer).unwrap();

    let provider = spawn_test_provider().await;
    let base = spawn_app(
        pharago_server::router_with_auth(AuthConfig {
            enabled: true,
            db: AuthDbSource::Existing(db),
            issuer: Some(provider.issuer.clone()),
            client_id: "test-client".to_string(),
            scopes: vec!["openid".into()],
            admin_subs: vec![],
            admin_emails: vec![],
        })
        .await,
    )
    .await;
    let client = reqwest::Client::new();

    // Runner is rejected on all user-management routes.
    for (method, path) in [
        ("GET", "/users".to_string()),
        ("PATCH", format!("/users/{}", victim.id)),
        ("DELETE", format!("/users/{}", victim.id)),
    ] {
        let resp = client
            .request(
                reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{base}{path}"),
            )
            .header("Authorization", bearer(&runner_token))
            .json(&serde_json::json!({ "role": "admin" }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "{method} {path} must require admin");
    }

    // Admin promotes the viewer.
    let resp = client
        .patch(format!("{base}/users/{}", victim.id))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "role": "editor" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.json::<Value>().await.unwrap()["role"], "editor");

    // Invalid role is rejected (4xx, CHECK constraint never hit).
    let resp = client
        .patch(format!("{base}/users/{}", victim.id))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "role": "boss" }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_client_error());

    // Last-admin guard: the only admin cannot demote or delete himself.
    let me_id = {
        let users: Value = client
            .get(format!("{base}/users"))
            .header("Authorization", bearer(&admin_token))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        users.as_array().unwrap().iter().find(|u| u["role"] == "admin").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let resp = client
        .patch(format!("{base}/users/{me_id}"))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "role": "viewer" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400, "last admin cannot be demoted");
    let resp = client
        .delete(format!("{base}/users/{me_id}"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400, "last admin cannot be deleted");

    // Delete works for non-last-admin users.
    let resp = client
        .delete(format!("{base}/users/{}", victim.id))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
    let users: Value = client
        .get(format!("{base}/users"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(users.as_array().unwrap().iter().all(|u| u["id"] != victim.id));
}

#[tokio::test]
async fn viewer_cannot_execute_but_editor_can() {
    let db = AuthDb::open_in_memory().unwrap();
    let viewer_token = seeded_token(&db, "view-sub", "view@example.local", Role::Viewer);
    let editor_token = seeded_token(&db, "edit-sub", "edit@example.local", Role::Editor);

    let provider = spawn_test_provider().await;
    let base = spawn_app(
        pharago_server::router_with_auth(AuthConfig {
            enabled: true,
            db: AuthDbSource::Existing(db),
            issuer: Some(provider.issuer.clone()),
            client_id: "test-client".to_string(),
            scopes: vec!["openid".into()],
            admin_subs: vec![],
            admin_emails: vec![],
        })
        .await,
    )
    .await;
    let client = reqwest::Client::new();
    let spec = ExecutionRequest::Http(HttpRequestSpec {
        url: "http://127.0.0.1:1/nope".into(),
        method: "GET".into(),
        headers: vec![],
        body: None,
    });

    let resp = client
        .post(format!("{base}/execute"))
        .header("Authorization", bearer(&viewer_token))
        .json(&spec)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "viewer must not start executions");

    let resp = client
        .post(format!("{base}/execute"))
        .header("Authorization", bearer(&editor_token))
        .json(&spec)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "editor may start executions");
    assert!(resp.json::<Value>().await.unwrap()["executionId"].is_string());
}

#[tokio::test]
async fn workspace_lifecycle_and_member_guards() {
    let (base, admin_token, provider) = spawn_authed_app().await;
    let client = reqwest::Client::new();

    // JIT-provision a second user via the real login flow.
    let (runner_token, _runner_user) = login_test_user(&base, &provider).await;

    // Any logged-in user can create a workspace and becomes its admin.
    let ws: Value = client
        .post(format!("{base}/workspaces"))
        .header("Authorization", bearer(&runner_token))
        .json(&serde_json::json!({ "name": "team-ws" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws["name"], "team-ws");
    let ws_id = ws["id"].as_str().unwrap().to_string();

    let mine: Value = client
        .get(format!("{base}/workspaces"))
        .header("Authorization", bearer(&runner_token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mine = mine.as_array().unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0]["id"], ws_id);
    assert_eq!(mine[0]["role"], "admin", "creator is workspace admin");

    // Admin (system admin, not a member) can add the second user by email...
    let resp = client
        .post(format!("{base}/workspaces/{ws_id}/members"))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "email": "admin@example.local", "role": "editor" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // ...but a plain runner (not workspace admin) cannot manage members.
    // The JIT runner IS workspace admin of ws_id, so exercise the guard with
    // a fresh workspace the runner does not belong to: the runner cannot list
    // its members.
    let other_ws: Value = client
        .post(format!("{base}/workspaces"))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "name": "admins-only" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let resp = client
        .get(format!("{base}/workspaces/{}/members", other_ws["id"].as_str().unwrap()))
        .header("Authorization", bearer(&runner_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "non-member cannot list another workspace's members");
    let resp = client
        .get(format!("{base}/workspaces/{}/members", other_ws["id"].as_str().unwrap()))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "system admin can list any workspace's members");

    let members: Value = client
        .get(format!("{base}/workspaces/{ws_id}/members"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(members.as_array().unwrap().len(), 2, "runner + admin@example.local");

    // Remove the admin membership again by email-resolved id.
    let members: Value = client
        .get(format!("{base}/workspaces/{ws_id}/members"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let added = members
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["email"] == "admin@example.local")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let resp = client
        .delete(format!("{base}/workspaces/{ws_id}/members/{added}"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);

    // Unknown user cannot be added.
    let resp = client
        .post(format!("{base}/workspaces/{ws_id}/members"))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "email": "ghost@example.local", "role": "viewer" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn disabled_auth_leaves_everything_open() {
    let base = spawn_app(pharago_server::router_with_auth(AuthConfig::disabled()).await).await;
    let client = reqwest::Client::new();

    let spec = ExecutionRequest::Http(HttpRequestSpec {
        url: "http://127.0.0.1:1/nope".into(),
        method: "GET".into(),
        headers: vec![],
        body: None,
    });
    let resp = client.post(format!("{base}/execute")).json(&spec).send().await.unwrap();
    assert_eq!(resp.status(), 200, "PHARAGO_AUTH=0 keeps /execute open without a token");
    assert!(resp.json::<Value>().await.unwrap()["executionId"].is_string());

    let resp = client.get(format!("{base}/users")).send().await.unwrap();
    assert_eq!(resp.status(), 404, "auth routes are not mounted when disabled");
}

/// Spawn an authed router with a given admin bootstrap config (fresh provider).
async fn spawn_app_with_admin_lists(
    admin_subs: Vec<String>,
    admin_emails: Vec<String>,
) -> (String, TestProvider) {
    let provider = spawn_test_provider().await;
    let app = pharago_server::router_with_auth(AuthConfig {
        enabled: true,
        db: AuthDbSource::InMemory,
        issuer: Some(provider.issuer.clone()),
        client_id: "test-client".to_string(),
        scopes: vec!["openid".into(), "email".into(), "profile".into()],
        admin_subs,
        admin_emails,
    })
    .await;
    (spawn_app(app).await, provider)
}

#[tokio::test]
async fn admin_bootstrap_env_promotes_matching_sub_to_system_admin() {
    let (base, provider) = spawn_app_with_admin_lists(vec![TEST_SUB.to_string()], vec![]).await;
    let (token, user) = login_test_user(&base, &provider).await;
    assert_eq!(user["role"], "admin", "matching sub is bootstrapped to system admin");

    // The bootstrapped admin can manage users.
    let resp = reqwest::Client::new()
        .get(format!("{base}/users"))
        .header("Authorization", bearer(&token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn admin_bootstrap_email_is_case_insensitive_and_non_match_stays_runner() {
    // Wrong sub; e-mail differs only in case from TEST_EMAIL.
    let (base, provider) = spawn_app_with_admin_lists(
        vec!["somebody-else".to_string()],
        vec!["Test-User@Example.Local".to_string()],
    )
    .await;
    let (token, user) = login_test_user(&base, &provider).await;
    assert_eq!(user["role"], "admin", "case-insensitive e-mail match bootstraps admin");
    let resp = reqwest::Client::new()
        .get(format!("{base}/users"))
        .header("Authorization", bearer(&token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // A user matching neither list stays a plain runner.
    let (base, provider) = spawn_app_with_admin_lists(
        vec!["other-sub".to_string()],
        vec!["chief@example.local".to_string()],
    )
    .await;
    let (_, user) = login_test_user(&base, &provider).await;
    assert_eq!(user["role"], "runner", "non-matching user keeps the JIT default role");
    let resp = reqwest::Client::new().get(format!("{base}/users")).send().await.unwrap();
    assert_eq!(resp.status(), 401, "no token, no access");
    let (runner_token, _) = login_test_user(&base, &provider).await;
    let resp = reqwest::Client::new()
        .get(format!("{base}/users"))
        .header("Authorization", bearer(&runner_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "runner cannot list users");
}

#[tokio::test]
async fn remove_member_blocks_last_workspace_admin() {
    let (base, admin_token, provider) = spawn_authed_app().await;
    let client = reqwest::Client::new();
    let (runner_token, runner_user) = login_test_user(&base, &provider).await;
    let runner_id = runner_user["id"].as_str().unwrap().to_string();

    // The runner creates a workspace and is its only admin.
    let ws: Value = client
        .post(format!("{base}/workspaces"))
        .header("Authorization", bearer(&runner_token))
        .json(&serde_json::json!({ "name": "solo-ws" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws_id = ws["id"].as_str().unwrap().to_string();

    // Add a second (non-admin) member.
    let resp = client
        .post(format!("{base}/workspaces/{ws_id}/members"))
        .header("Authorization", bearer(&admin_token))
        .json(&serde_json::json!({ "email": "admin@example.local", "role": "editor" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let editor_id = resp.json::<Value>().await.unwrap()["user_id"].as_str().unwrap().to_string();

    // Removing the sole workspace admin is refused — even by the system admin.
    let resp = client
        .delete(format!("{base}/workspaces/{ws_id}/members/{runner_id}"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400, "last workspace admin cannot be removed");

    // Removing the non-admin member works.
    let resp = client
        .delete(format!("{base}/workspaces/{ws_id}/members/{editor_id}"))
        .header("Authorization", bearer(&admin_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 204);
}

/// Authed router with a single seeded user + token of the given role.
async fn spawn_app_with_role(role: Role) -> (String, String) {
    let db = AuthDb::open_in_memory().unwrap();
    let token = seeded_token(&db, "q-sub", "q@example.local", role);
    let provider = spawn_test_provider().await;
    let app = pharago_server::router_with_auth(AuthConfig {
        enabled: true,
        db: AuthDbSource::Existing(db),
        issuer: Some(provider.issuer.clone()),
        client_id: "test-client".to_string(),
        scopes: vec!["openid".into()],
        admin_subs: vec![],
        admin_emails: vec![],
    })
    .await;
    (spawn_app(app).await, token)
}

#[tokio::test]
async fn token_query_param_authenticates_post_and_websocket() {
    let (base, token) = spawn_app_with_role(Role::Editor).await;
    let client = reqwest::Client::new();
    let spec = ExecutionRequest::Http(HttpRequestSpec {
        url: "http://127.0.0.1:1/nope".into(),
        method: "GET".into(),
        headers: vec![],
        body: None,
    });

    // POST /execute?token=<valid> starts the execution without any header.
    let resp =
        client.post(format!("{base}/execute?token={token}")).json(&spec).send().await.unwrap();
    assert_eq!(resp.status(), 200, "valid query token authenticates POST");
    let execution_id =
        resp.json::<Value>().await.unwrap()["executionId"].as_str().unwrap().to_string();

    // An invalid query token is rejected like a missing one.
    let resp = client.post(format!("{base}/execute?token=bogus")).json(&spec).send().await.unwrap();
    assert_eq!(resp.status(), 401, "invalid query token must be rejected");

    // WebSocket with ?token=<valid>: events stream until the terminal close.
    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "{}/execute/{execution_id}/events?token={token}",
        base.replace("http", "ws")
    ))
    .await
    .expect("valid query token must authenticate the WebSocket upgrade");
    let (_, mut read) = ws.split();
    let mut kinds: Vec<String> = Vec::new();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), read.next())
            .await
            .expect("timed out waiting for event")
            .unwrap()
            .unwrap();
        match msg {
            Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                let kind = event["kind"].as_str().unwrap().to_string();
                let terminal = matches!(kind.as_str(), "completed" | "failed" | "cancelled");
                kinds.push(kind);
                if terminal {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    assert_eq!(kinds.first().map(String::as_str), Some("started"), "kinds: {kinds:?}");
    // The target is unreachable, so the execution must end in failed.
    assert_eq!(kinds.last().map(String::as_str), Some("failed"), "kinds: {kinds:?}");

    // WebSocket with ?token=<invalid>: 401 before the upgrade.
    let err = tokio_tungstenite::connect_async(format!(
        "{}/execute/{execution_id}/events?token=bogus",
        base.replace("http", "ws")
    ))
    .await
    .expect_err("invalid query token must refuse the WebSocket upgrade");
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), 401, "upgrade refused with 401");
        }
        other => panic!("expected HTTP error response, got: {other}"),
    }
}
