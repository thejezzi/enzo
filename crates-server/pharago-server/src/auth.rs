//! Auth wiring for the runner: OIDC browser-login endpoints under `/auth`,
//! session middleware protecting every other route, and admin/user +
//! workspace-membership management.
//!
//! Configuration (env):
//! - `PHARAGO_AUTH` = `0` disables everything: every route is open and no
//!   `/auth`, `/users`, `/workspaces` routes are mounted (shortcut: this is
//!   the backward-compat / no-IdP E2E mode, not for exposed deployments).
//! - `PHARAGO_AUTH_DB`: SQLite path for the auth store (default
//!   `pharago-auth.db` in the working directory).
//! - `PHARAGO_OIDC_ISSUER` / `PHARAGO_OIDC_CLIENT_ID`: the OIDC provider;
//!   without an issuer the session layer still works but login answers 503.
//! - `PHARAGO_ADMIN_SUB`: comma-separated OIDC `sub` values. A login whose
//!   `sub` matches is promoted to system admin (first-admin bootstrap).
//! - `PHARAGO_ADMIN_EMAIL`: comma-separated e-mail addresses (case-
//!   insensitive), promoted likewise.
//!
//! Cookie contract: sessions authenticate via `Authorization: Bearer <token>`
//! first; the callback additionally sets a `pharago_token` cookie (HttpOnly,
//! Path=/, SameSite=Lax) so browser WebSocket clients that cannot set headers
//! still authenticate. As a last fallback, `?token=<token>` on any route is
//! accepted (desktop-client WebSocket; see `session_token`).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use pharago_auth::{
    AuthDb, OidcClient, OidcClientConfig, Role, User, Workspace, create_session, delete_session,
    find_valid_session, generate_verifier, purge_expired,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Cookie fallback for clients that cannot set headers (browser WebSocket).
pub const SESSION_COOKIE: &str = "pharago_token";
/// Login attempts (state/nonce/verifier) live for 10 minutes.
const LOGIN_TTL_SECS: i64 = 600;
/// How often the periodic expired-session purge runs.
const PURGE_INTERVAL_SECS: u64 = 600;
/// Opaque session tokens are valid for 24h.
pub const SESSION_TTL_SECS: i64 = 60 * 60 * 24;
/// Default DB path, next to where the runner runs.
pub const DEFAULT_DB_PATH: &str = "pharago-auth.db";

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Where the auth store lives.
pub enum AuthDbSource {
    /// Open (and migrate) a SQLite file at this path.
    Path(String),
    /// Ephemeral in-memory store (tests).
    InMemory,
    /// Use this already-populated store (tests seeding users/sessions).
    Existing(AuthDb),
}

pub struct AuthConfig {
    pub enabled: bool,
    pub db: AuthDbSource,
    pub issuer: Option<String>,
    pub client_id: String,
    pub scopes: Vec<String>,
    /// OIDC `sub` values promoted to system admin at login (bootstrap).
    pub admin_subs: Vec<String>,
    /// E-mail addresses promoted likewise, compared case-insensitively.
    pub admin_emails: Vec<String>,
}

impl AuthConfig {
    /// Comma-separated env list, trimmed, empty entries dropped.
    fn env_list(key: &str) -> Vec<String> {
        std::env::var(key)
            .ok()
            .map(|v| {
                v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
            })
            .unwrap_or_default()
    }

    /// Env-driven configuration for the real runner process.
    pub fn from_env() -> Self {
        let enabled = std::env::var("PHARAGO_AUTH").map(|v| v != "0").unwrap_or(true);
        let db_path = std::env::var("PHARAGO_AUTH_DB").unwrap_or_else(|_| DEFAULT_DB_PATH.into());
        Self {
            enabled,
            db: AuthDbSource::Path(db_path),
            issuer: std::env::var("PHARAGO_OIDC_ISSUER").ok().filter(|s| !s.is_empty()),
            client_id: std::env::var("PHARAGO_OIDC_CLIENT_ID")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "pharago".to_string()),
            scopes: vec!["openid".into(), "email".into(), "profile".into()],
            admin_subs: Self::env_list("PHARAGO_ADMIN_SUB"),
            admin_emails: Self::env_list("PHARAGO_ADMIN_EMAIL"),
        }
    }

    /// Everything open, no auth routes — backward-compat / no-IdP mode.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            db: AuthDbSource::InMemory,
            issuer: None,
            client_id: "pharago".to_string(),
            scopes: vec!["openid".into()],
            admin_subs: vec![],
            admin_emails: vec![],
        }
    }
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

struct Inner {
    db: Arc<AuthDb>,
    oidc: Option<OidcClient>,
    session_ttl_secs: i64,
    pending: Mutex<HashMap<String, PendingLogin>>,
    admin_subs: Vec<String>,
    /// Lowercased for case-insensitive comparison.
    admin_emails: Vec<String>,
}

#[derive(Clone)]
pub struct AuthState(Arc<Inner>);

struct PendingLogin {
    nonce: String,
    verifier: String,
    redirect_uri: String,
    created_at: i64,
}

impl AuthState {
    async fn new(cfg: AuthConfig) -> Self {
        let db = Arc::new(match cfg.db {
            AuthDbSource::Existing(db) => db,
            AuthDbSource::InMemory => {
                AuthDb::open_in_memory().expect("in-memory auth db must open")
            }
            AuthDbSource::Path(path) => AuthDb::open_sqlite(&path)
                .unwrap_or_else(|e| panic!("cannot open auth db {path}: {e}")),
        });
        let oidc = match &cfg.issuer {
            Some(issuer) => match OidcClient::new(
                reqwest::Client::new(),
                OidcClientConfig {
                    issuer: issuer.clone(),
                    client_id: cfg.client_id.clone(),
                    scopes: cfg.scopes.clone(),
                },
            )
            .await
            {
                Ok(client) => Some(client),
                Err(e) => {
                    log::warn!("OIDC discovery for {issuer} failed, /auth/login is disabled: {e}");
                    None
                }
            },
            None => {
                log::warn!(
                    "PHARAGO_OIDC_ISSUER not set; /auth/login is disabled (sessions still enforced)"
                );
                None
            }
        };
        Self(Arc::new(Inner {
            db,
            oidc,
            session_ttl_secs: SESSION_TTL_SECS,
            pending: Mutex::new(HashMap::new()),
            admin_subs: cfg.admin_subs,
            admin_emails: cfg.admin_emails.iter().map(|e| e.to_lowercase()).collect(),
        }))
    }

    /// Bootstrap check: is this login on the configured admin list?
    fn is_bootstrap_admin(&self, sub: &str, email: Option<&str>) -> bool {
        if self.0.admin_subs.iter().any(|s| s == sub) {
            return true;
        }
        email.is_some_and(|e| {
            let e = e.to_lowercase();
            self.0.admin_emails.iter().any(|m| *m == e)
        })
    }

    /// Periodic cleanup of expired sessions and stale login attempts.
    fn spawn_purge(&self) {
        let db = Arc::clone(&self.0.db);
        let pending_state = self.0.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(PURGE_INTERVAL_SECS));
            loop {
                interval.tick().await;
                if let Err(e) = purge_expired(&db) {
                    log::warn!("session purge failed: {e}");
                }
                let cutoff = now_secs() - LOGIN_TTL_SECS;
                pending_state.pending.lock().unwrap().retain(|_, p| p.created_at > cutoff);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Middleware
// ---------------------------------------------------------------------------

/// Extract the session token: `Authorization: Bearer <token>` first, then the
/// `pharago_token` cookie (browser WebSocket fallback), then the `?token=`
/// query parameter (desktop-client WebSocket fallback, which can set neither
/// headers nor cross-origin cookies).
/// shortcut: query tokens can end up in access logs — tolerated for local
/// use, remove this fallback before exposing the runner publicly.
fn session_token(req: &Request) -> Option<String> {
    if let Some(auth) = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth.strip_prefix("Bearer ") {
            return Some(token.trim().to_string());
        }
    }
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok());
    if let Some(token) = cookie.and_then(|cookie| {
        cookie.split(';').find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            (k == SESSION_COOKIE).then(|| v.to_string())
        })
    }) {
        return Some(token);
    }
    url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
}

/// Protects every route: resolves the session token to a user and stores it
/// in request extensions (`Option<User>`).
pub async fn require_session(
    State(auth): State<AuthState>,
    mut req: Request,
    next: Next,
) -> Response {
    let user = session_token(&req)
        .and_then(|token| find_valid_session(&auth.0.db, &token).ok().flatten())
        .and_then(|session| auth.0.db.get_user(&session.user_id).ok().flatten());
    match user {
        Some(user) => {
            req.extensions_mut().insert(Some(user));
            next.run(req).await
        }
        None => err(StatusCode::UNAUTHORIZED, "missing or invalid session token"),
    }
}

/// `/execute` is reserved for roles that may start executions (viewer is read-only).
pub async fn require_execute_role(req: Request, next: Next) -> Response {
    match req.extensions().get::<Option<User>>().and_then(|u| u.as_ref().map(|u| u.role)) {
        Some(Role::Viewer) => err(StatusCode::FORBIDDEN, "role 'viewer' may not start executions"),
        Some(_) => next.run(req).await,
        None => err(StatusCode::UNAUTHORIZED, "missing or invalid session token"),
    }
}

// ---------------------------------------------------------------------------
// Error helpers
// ---------------------------------------------------------------------------

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn bad_request(msg: impl Into<String>) -> Response {
    err(StatusCode::BAD_REQUEST, msg)
}

fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Response> {
    match body {
        Ok(Json(body)) => Ok(body),
        Err(rejection) => Err(bad_request(rejection.body_text())),
    }
}

/// Unwraps the user the session middleware stored in the extensions.
/// 401 when absent (defensive).
fn require_user(maybe: Option<User>) -> Result<User, Response> {
    maybe.ok_or_else(|| err(StatusCode::UNAUTHORIZED, "missing or invalid session token"))
}

/// Reject non-admin callers.
fn require_admin(user: &User) -> Result<(), Response> {
    if user.role == Role::Admin {
        Ok(())
    } else {
        Err(err(StatusCode::FORBIDDEN, "system admin role required"))
    }
}

// ---------------------------------------------------------------------------
// Login endpoints (unprotected)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct LoginQuery {
    redirect_uri: String,
}

/// GET /auth/login?redirect_uri=... — starts a login attempt; the caller sends
/// the user's browser to `authorize_url` and later receives the code at
/// `redirect_uri` (which the callback must match exactly).
pub async fn login(Extension(auth): Extension<AuthState>, Query(q): Query<LoginQuery>) -> Response {
    let Some(oidc) = &auth.0.oidc else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth provider not configured (set PHARAGO_OIDC_ISSUER)",
        );
    };
    let state = uuid::Uuid::new_v4().to_string();
    let nonce = uuid::Uuid::new_v4().to_string();
    let verifier = generate_verifier();
    let authorize_url = match oidc.authorize_url(&q.redirect_uri, &state, &nonce, &verifier) {
        Ok(url) => url,
        Err(e) => return err(StatusCode::BAD_GATEWAY, format!("cannot build authorize url: {e}")),
    };
    auth.0.pending.lock().unwrap().insert(
        state.clone(),
        PendingLogin { nonce, verifier, redirect_uri: q.redirect_uri, created_at: now_secs() },
    );
    Json(json!({ "authorize_url": authorize_url, "state": state })).into_response()
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: String,
    state: String,
}

/// GET /auth/callback?code=&state= — verifies state, exchanges the code,
/// validates the ID token (nonce), JIT-provisions the user (role `runner`)
/// and creates a session. Returns `{token, user: {id, email, role}}`.
pub async fn callback(
    Extension(auth): Extension<AuthState>,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let Some(oidc) = &auth.0.oidc else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth provider not configured (set PHARAGO_OIDC_ISSUER)",
        );
    };
    let pending = auth.0.pending.lock().unwrap().remove(&q.state);
    let Some(pending) = pending else {
        return bad_request("unknown, expired or already-used state");
    };
    if pending.created_at <= now_secs() - LOGIN_TTL_SECS {
        return bad_request("login attempt expired, start a new /auth/login");
    }

    let tokens = match oidc.exchange_code(&q.code, &pending.redirect_uri, &pending.verifier).await {
        Ok(tokens) => tokens,
        Err(e) => return bad_request(format!("code exchange failed: {e}")),
    };
    let Some(id_token) = tokens.id_token else {
        return bad_request("provider did not issue an id_token");
    };
    let claims = match oidc.validate_id_token(&id_token, &pending.nonce).await {
        Ok(claims) => claims,
        Err(e) => return err(StatusCode::UNAUTHORIZED, format!("ID token rejected: {e}")),
    };

    // JIT provisioning: first login creates the user with role `runner`.
    let mut user = match auth.0.db.upsert_user_by_sub(
        &claims.sub,
        claims.email.as_deref(),
        claims.name.as_deref(),
        Role::Runner,
    ) {
        Ok(user) => user,
        Err(e) => {
            return err(StatusCode::INTERNAL_SERVER_ERROR, format!("provisioning failed: {e}"));
        }
    };
    // Admin bootstrap: configured subs/emails are promoted on first login.
    if user.role != Role::Admin && auth.is_bootstrap_admin(&claims.sub, user.email.as_deref()) {
        if let Err(e) = auth.0.db.set_user_role(&user.id, Role::Admin) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, format!("admin bootstrap failed: {e}"));
        }
        log::info!("bootstrapped admin user {}", user.email.as_deref().unwrap_or(&user.id));
        user = match auth.0.db.get_user(&user.id) {
            Ok(Some(user)) => user,
            Err(e) => {
                return err(StatusCode::INTERNAL_SERVER_ERROR, format!("reload failed: {e}"));
            }
            Ok(None) => return err(StatusCode::INTERNAL_SERVER_ERROR, "user vanished"),
        };
    }
    let (token, expires_at) = match create_session(&auth.0.db, &user.id, auth.0.session_ttl_secs) {
        Ok(result) => result,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("session failed: {e}")),
    };
    let mut resp = Json(json!({
        "token": token,
        "expires_at": expires_at,
        "user": { "id": user.id, "email": user.email, "role": user.role },
    }))
    .into_response();
    // shortcut: no `Secure` flag — the runner serves plain HTTP on localhost.
    let cookie = format!(
        "{}={token}; HttpOnly; Path=/; Max-Age={}; SameSite=Lax",
        SESSION_COOKIE, auth.0.session_ttl_secs
    );
    if let Ok(v) = cookie.parse() {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

// ---------------------------------------------------------------------------
// Session endpoints (protected)
// ---------------------------------------------------------------------------

/// GET /auth/me
pub async fn me(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    req: Request,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    // The session row itself, so the client can see the expiry.
    let expires_at = session_token(&req)
        .and_then(|t| find_valid_session(&auth.0.db, &t).ok().flatten())
        .map(|s| s.expires_at);
    Json(json!({
        "id": user.id,
        "email": user.email,
        "name": user.name,
        "role": user.role,
        "expires_at": expires_at,
    }))
    .into_response()
}

/// POST /auth/logout — deletes the caller's session.
pub async fn logout(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    req: Request,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let _ = user;
    if let Some(token) = session_token(&req) {
        if let Err(e) = delete_session(&auth.0.db, &token) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, format!("logout failed: {e}"));
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

// ---------------------------------------------------------------------------
// User management (system admin only)
// ---------------------------------------------------------------------------

/// GET /users
pub async fn list_users(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_admin(&user) {
        return resp;
    }
    match auth.0.db.list_users() {
        Ok(users) => Json(users).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("list users failed: {e}")),
    }
}

#[derive(Deserialize)]
pub struct UpdateUserBody {
    role: Role,
}

/// PATCH /users/:id {role} — the last admin cannot lose the admin role.
pub async fn update_user(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    Path(id): Path<String>,
    body: Result<Json<UpdateUserBody>, JsonRejection>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_admin(&user) {
        return resp;
    }
    let Ok(body) = json_body(body) else {
        return bad_request("expected JSON body {\"role\": \"admin|editor|runner|viewer\"}");
    };
    let target = match auth.0.db.get_user(&id) {
        Ok(Some(user)) => user,
        Ok(None) => return err(StatusCode::NOT_FOUND, "no such user"),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("lookup failed: {e}")),
    };
    if let Err(resp) = last_admin_guard(&auth.0.db, &target, body.role != Role::Admin) {
        return resp;
    }
    if let Err(e) = auth.0.db.set_user_role(&id, body.role) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, format!("update failed: {e}"));
    }
    match auth.0.db.get_user(&id) {
        Ok(Some(user)) => Json(user).into_response(),
        Ok(None) => err(StatusCode::NOT_FOUND, "no such user"),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("reload failed: {e}")),
    }
}

/// DELETE /users/:id — removes the user (sessions and memberships cascade).
/// The last admin cannot be deleted.
pub async fn delete_user(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    Path(id): Path<String>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if let Err(resp) = require_admin(&user) {
        return resp;
    }
    let target = match auth.0.db.get_user(&id) {
        Ok(Some(user)) => user,
        Ok(None) => return err(StatusCode::NOT_FOUND, "no such user"),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("lookup failed: {e}")),
    };
    if let Err(resp) = last_admin_guard(&auth.0.db, &target, true) {
        return resp;
    }
    match auth.0.db.delete_user(&id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => err(StatusCode::NOT_FOUND, "no such user"),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("delete failed: {e}")),
    }
}

/// Guard: refuses when the change would remove the last remaining admin.
fn last_admin_guard(db: &AuthDb, target: &User, loses_admin: bool) -> Result<(), Response> {
    if target.role == Role::Admin && loses_admin {
        let admins = db.count_admins().map_err(|e| {
            err(StatusCode::INTERNAL_SERVER_ERROR, format!("admin count failed: {e}"))
        })?;
        if admins <= 1 {
            return Err(bad_request("cannot remove the last admin"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

/// GET /workspaces — the caller's workspaces with their role in each.
pub async fn list_workspaces(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    match auth.0.db.workspaces_for_user(&user.id) {
        Ok(list) => Json(list).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("list failed: {e}")),
    }
}

#[derive(Deserialize)]
pub struct CreateWorkspaceBody {
    name: String,
}

/// POST /workspaces {name} — any authenticated user; the creator becomes
/// workspace admin.
pub async fn create_workspace(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    body: Result<Json<CreateWorkspaceBody>, JsonRejection>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let Ok(body) = json_body(body) else {
        return bad_request("expected JSON body {\"name\": ...}");
    };
    if body.name.trim().is_empty() {
        return bad_request("workspace name must not be empty");
    }
    let ws = match auth.0.db.create_workspace(body.name.trim()) {
        Ok(ws) => ws,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("create failed: {e}")),
    };
    if let Err(e) = auth.0.db.upsert_membership(&user.id, &ws.id, Role::Admin) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, format!("membership failed: {e}"));
    }
    Json(Workspace { id: ws.id, name: ws.name }).into_response()
}

/// Workspace-level admin check: system admin OR workspace admin. Also 404s
/// unknown workspaces.
async fn workspace_admin(
    auth: &AuthState,
    caller: &User,
    workspace_id: &str,
) -> Result<(), Response> {
    if auth.0.db.get_workspace(workspace_id).ok().flatten().is_none() {
        return Err(err(StatusCode::NOT_FOUND, "no such workspace"));
    }
    if caller.role == Role::Admin {
        return Ok(());
    }
    match auth.0.db.get_membership(&caller.id, workspace_id) {
        Ok(Some(Role::Admin)) => Ok(()),
        Ok(_) => Err(err(StatusCode::FORBIDDEN, "workspace admin role required")),
        Err(e) => {
            Err(err(StatusCode::INTERNAL_SERVER_ERROR, format!("membership check failed: {e}")))
        }
    }
}

#[derive(Deserialize)]
pub struct AddMemberBody {
    user_id: Option<String>,
    email: Option<String>,
    role: Role,
}

/// POST /workspaces/:id/members {email|user_id, role} — workspace admin or
/// system admin only.
pub async fn add_member(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    Path(workspace_id): Path<String>,
    body: Result<Json<AddMemberBody>, JsonRejection>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if let Err(resp) = workspace_admin(&auth, &user, &workspace_id).await {
        return resp;
    }
    let Ok(body) = json_body(body) else {
        return bad_request("expected JSON body {\"user_id\"|\"email\": ..., \"role\": ...}");
    };
    let member = if let Some(user_id) = body.user_id.as_deref().filter(|s| !s.is_empty()) {
        auth.0.db.get_user(user_id)
    } else if let Some(email) = body.email.as_deref().filter(|s| !s.is_empty()) {
        auth.0.db.get_user_by_email(email)
    } else {
        return bad_request("provide user_id or email");
    };
    let member = match member {
        Ok(Some(user)) => user,
        Ok(None) => return err(StatusCode::NOT_FOUND, "no such user"),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("lookup failed: {e}")),
    };
    if let Err(e) = auth.0.db.upsert_membership(&member.id, &workspace_id, body.role) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, format!("add member failed: {e}"));
    }
    Json(json!({ "user_id": member.id, "email": member.email, "role": body.role })).into_response()
}

/// GET /workspaces/:id/members — any member of the workspace (or system admin).
pub async fn list_members(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    Path(workspace_id): Path<String>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if auth.0.db.get_workspace(&workspace_id).ok().flatten().is_none() {
        return err(StatusCode::NOT_FOUND, "no such workspace");
    }
    let is_member = auth.0.db.get_membership(&user.id, &workspace_id).ok().flatten().is_some();
    if !is_member && user.role != Role::Admin {
        return err(StatusCode::FORBIDDEN, "workspace membership required");
    }
    match auth.0.db.workspace_members(&workspace_id) {
        Ok(members) => Json(members).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("list failed: {e}")),
    }
}

/// DELETE /workspaces/:id/members/:userId — workspace admin or system admin.
pub async fn remove_member(
    Extension(auth): Extension<AuthState>,
    Extension(maybe_user): Extension<Option<User>>,
    Path((workspace_id, member_id)): Path<(String, String)>,
) -> Response {
    let user = match require_user(maybe_user) {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if let Err(resp) = workspace_admin(&auth, &user, &workspace_id).await {
        return resp;
    }
    // Last-workspace-admin guard: refuse to remove the only admin.
    if auth.0.db.get_membership(&member_id, &workspace_id).ok().flatten() == Some(Role::Admin) {
        let admins = match auth.0.db.count_ws_admins(&workspace_id) {
            Ok(admins) => admins,
            Err(e) => {
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("workspace admin count failed: {e}"),
                );
            }
        };
        if admins <= 1 {
            return bad_request("cannot remove the last workspace admin");
        }
    }
    match auth.0.db.delete_membership(&member_id, &workspace_id) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => err(StatusCode::NOT_FOUND, "no such membership"),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("remove failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Router assembly
// ---------------------------------------------------------------------------

/// The protected router: all routes wrapped in the session middleware, with
/// `/execute` additionally restricted away from viewers. `/auth/login` and
/// `/auth/callback` sit inside the middleware too but never read the user.
pub async fn router_with_auth(auth_cfg: AuthConfig) -> Router {
    let app = if auth_cfg.enabled {
        let auth = AuthState::new(auth_cfg).await;
        auth.spawn_purge();
        // Public: the browser-facing login entry points (no session needed).
        let public = Router::new()
            .route("/auth/login", axum::routing::get(login))
            .route("/auth/callback", axum::routing::get(callback));
        // Protected: everything else requires a valid session; `/execute`
        // additionally rejects viewers.
        let protected = Router::new()
            .route("/auth/me", axum::routing::get(me))
            .route("/auth/logout", axum::routing::post(logout))
            .route("/users", axum::routing::get(list_users))
            .route("/users/:id", axum::routing::patch(update_user).delete(delete_user))
            .route("/workspaces", axum::routing::get(list_workspaces).post(create_workspace))
            .route("/workspaces/:id/members", axum::routing::get(list_members).post(add_member))
            .route("/workspaces/:id/members/:user_id", axum::routing::delete(remove_member))
            .route(
                "/execute",
                axum::routing::post(crate::execute)
                    .route_layer(axum::middleware::from_fn(require_execute_role)),
            )
            .route("/execute/:id/events", axum::routing::get(crate::events_ws))
            .layer(axum::middleware::from_fn_with_state(auth.clone(), require_session));
        protected.merge(public).layer(Extension(auth.clone()))
    } else {
        Router::new()
            .route("/execute", axum::routing::post(crate::execute))
            .route("/execute/:id/events", axum::routing::get(crate::events_ws))
    };
    app.layer(axum::middleware::from_fn(crate::allow_webview_cors))
        .with_state(crate::Registry::default())
}
