//! Browser-based login for the pharago runner.
//!
//! The runner delegates authentication to an OIDC provider, so the client
//! cannot collect credentials itself. Instead it binds an ephemeral loopback
//! listener, asks the runner for an authorize URL pointing back at that
//! listener, opens the system browser, and catches the IdP's redirect — the
//! code+state pair is then exchanged at the runner for a bearer token.
//!
//! No Tauri here: how the browser opens is injected by the caller, which keeps
//! this testable in-process. State validation (replay protection) is the
//! server's job; the client only forwards what it received.

use serde::Deserialize;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use yaak_rpc_schema::{PharagoLoginResult, PharagoUser};

/// How long the whole flow (start, browser redirect, exchange) may take.
pub const DEFAULT_LOGIN_TIMEOUT: Duration = Duration::from_secs(120);

/// The runner's `/auth/login` response.
#[derive(Debug, Deserialize)]
struct LoginStart {
    authorize_url: String,
    #[allow(dead_code)] // Login-Response state; the callback uses the redirect state instead
    state: String,
}

/// The runner's `/auth/callback` response (wire keys are snake_case).
#[derive(Debug, Deserialize)]
struct CallbackResponse {
    token: String,
    // Epoch seconds (i64) as sent by the runner's /auth/callback
    expires_at: Option<i64>,
    user: CallbackUser,
}

#[derive(Debug, Deserialize)]
struct CallbackUser {
    id: String,
    email: String,
    role: String,
}

/// Runs the full browser login against `runner_url`, opening the browser via
/// `open_browser`, and resolves with the runner session or a user-facing error.
pub async fn loopback_login(
    runner_url: &str,
    open_browser: impl Fn(String) + Send + 'static,
) -> Result<PharagoLoginResult, String> {
    loopback_login_with_timeout(runner_url, open_browser, DEFAULT_LOGIN_TIMEOUT).await
}

/// [`loopback_login`] with an explicit total timeout (tests use a short one).
pub async fn loopback_login_with_timeout(
    runner_url: &str,
    open_browser: impl Fn(String) + Send + 'static,
    timeout: Duration,
) -> Result<PharagoLoginResult, String> {
    match tokio::time::timeout(timeout, login(runner_url, open_browser)).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "Sign-in timed out after {}s — no sign-in window completed in the browser",
            timeout.as_secs()
        )),
    }
}

async fn login(
    runner_url: &str,
    open_browser: impl Fn(String) + Send + 'static,
) -> Result<PharagoLoginResult, String> {
    let base = Url::parse(runner_url).map_err(|e| format!("Runner URL is invalid: {e}"))?;

    // The listener decides the redirect_uri, so bind it first.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Could not open a local port for the sign-in redirect: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not read the local sign-in port: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let mut login_url = base.clone();
    login_url.set_path("/auth/login");
    login_url.query_pairs_mut().append_pair("redirect_uri", &redirect_uri);

    let body = get_json_body(&login_url).await?;
    let start: LoginStart = serde_json::from_str(&body)
        .map_err(|e| format!("Runner sent an unexpected /auth/login response: {e}"))?;

    open_browser(start.authorize_url);

    let (code, state) = await_callback(&listener).await?;

    let mut callback_url = base;
    callback_url.set_path("/auth/callback");
    callback_url.query_pairs_mut().append_pair("code", &code).append_pair("state", &state);

    let body = get_json_body(&callback_url).await?;
    let response: CallbackResponse = serde_json::from_str(&body)
        .map_err(|e| format!("Runner sent an unexpected /auth/callback response: {e}"))?;

    Ok(PharagoLoginResult {
        token: response.token,
        expires_at: response.expires_at.map(|e| e.to_string()),
        user: PharagoUser {
            id: response.user.id,
            email: response.user.email,
            role: response.user.role,
        },
    })
}

/// GETs a runner endpoint and returns the body, mapping non-2xx responses to
/// errors that carry the runner's text.
async fn get_json_body(url: &Url) -> Result<String, String> {
    let response = reqwest::Client::new()
        .get(url.clone())
        .send()
        .await
        .map_err(|e| format!("Could not reach the runner at {url}: {e}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Runner rejected the sign-in ({status}): {}", text.trim()));
    }
    Ok(text)
}

/// Reads exactly one request from the loopback listener and returns its
/// `(code, state)` query parameters.
async fn await_callback(listener: &TcpListener) -> Result<(String, String), String> {
    let (mut stream, _) =
        listener.accept().await.map_err(|e| format!("Sign-in redirect listener failed: {e}"))?;

    let request_line = read_request_line(&mut stream).await?;
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|_| "Malformed sign-in redirect".to_string())?;

    if url.path() != "/callback" {
        let _ = write_html(&mut stream, "404 Not Found", "Sign-in failed — unknown path.").await;
        return Err(format!("Unexpected path on the sign-in listener: {}", url.path()));
    }

    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (key, value) in url.query_pairs() {
        match &*key {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            _ => {}
        }
    }

    if let Some(error) = error {
        let _ = write_html(
            &mut stream,
            "400 Bad Request",
            "Sign-in failed — the identity provider reported an error. You can close this window.",
        )
        .await;
        return Err(format!("Sign-in was rejected by the identity provider: {error}"));
    }

    let (code, state) = match (code, state) {
        (Some(code), Some(state)) => (code, state),
        _ => {
            let _ = write_html(
                &mut stream,
                "400 Bad Request",
                "Sign-in failed — the redirect was missing its parameters.",
            )
            .await;
            return Err("Sign-in redirect is missing code or state".to_string());
        }
    };

    write_html(&mut stream, "200 OK", "Sign-in complete — you can close this window.").await?;
    Ok((code, state))
}

/// Reads from the socket until the end of the request headers, then returns
/// the request line (`GET /callback?... HTTP/1.1`).
async fn read_request_line(stream: &mut TcpStream) -> Result<String, String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|e| format!("Failed to read the sign-in redirect: {e}"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        // Headers end the request; nothing past them matters to us
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 16 * 1024 {
            return Err("Sign-in redirect request is too large".to_string());
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next().unwrap_or_default().to_string();
    if line.is_empty() {
        return Err("Empty sign-in redirect request".to_string());
    }
    Ok(line)
}

async fn write_html(
    stream: &mut TcpStream,
    status_line: &str,
    message: &str,
) -> Result<(), String> {
    let body = format!("<html><body><p>{message}</p></body></html>");
    let response = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|e| format!("Failed to answer the sign-in redirect: {e}"))?;
    stream.flush().await.map_err(|e| format!("Failed to answer the sign-in redirect: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream as StdTcpStream;
    use std::sync::mpsc;

    /// In-process mock of the runner: serves /auth/login (echoing redirect_uri
    /// into authorize_url, like the IdP flow needs) and /auth/callback.
    fn spawn_mock_runner() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => return,
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                let body = if path.starts_with("/auth/login") {
                    let redirect_uri =
                        path.split("redirect_uri=").nth(1).unwrap_or("http://127.0.0.1:9/callback");
                    format!(
                        r#"{{"authorize_url":"http://idp.test/authorize?redirect_uri={redirect_uri}","state":"st_123"}}"#
                    )
                } else if path.starts_with("/auth/callback") {
                    assert!(path.contains("code=cd_456"), "code missing: {path}");
                    assert!(path.contains("state=st_123"), "state missing: {path}");
                    // Mirrors the real wire contract: expires_at is a JSON NUMBER (epoch seconds)
                    r#"{"token":"tok_789","expires_at":1893456000,"user":{"id":"us_1","email":"a@b.c","role":"admin"}}"#.to_string()
                } else {
                    panic!("mock runner got unexpected path: {path}");
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    /// Fakes the browser leg: the open_browser closure forwards the authorize
    /// URL to a thread that GETs the loopback redirect with code+state.
    fn browser_leg(query: &'static str) -> (impl Fn(String) + Send + 'static,) {
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let Ok(authorize_url) = rx.recv() else { return };
            let url = Url::parse(&authorize_url).unwrap();
            let redirect_uri = url
                .query_pairs()
                .find(|(k, _)| k == "redirect_uri")
                .map(|(_, v)| v.into_owned())
                .unwrap();
            let redirect = Url::parse(&redirect_uri).unwrap();
            let port = redirect.port().unwrap();
            let mut stream =
                StdTcpStream::connect(("127.0.0.1", port)).expect("connect to loopback listener");
            let request = format!(
                "GET {}{query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
                redirect.path()
            );
            stream.write_all(request.as_bytes()).unwrap();
            let mut buf = String::new();
            let _ = stream.read_to_string(&mut buf);
            assert!(buf.contains("Sign-in"), "no sign-in page rendered: {buf}");
        });
        (move |url: String| {
            tx.send(url).expect("browser leg already shut down");
        },)
    }

    #[tokio::test]
    async fn full_flow_returns_token_and_user() {
        let runner = spawn_mock_runner();
        let (open_browser,) = browser_leg("?code=cd_456&state=st_123");

        let result = loopback_login(&runner, open_browser).await.unwrap();

        assert_eq!(result.token, "tok_789");
        assert_eq!(result.expires_at.as_deref(), Some("1893456000"));
        assert_eq!(result.user.id, "us_1");
        assert_eq!(result.user.email, "a@b.c");
        assert_eq!(result.user.role, "admin");
    }

    #[tokio::test]
    async fn error_query_is_rejected() {
        let runner = spawn_mock_runner();
        let (open_browser,) = browser_leg("?error=access_denied");

        let err = loopback_login(&runner, open_browser).await.unwrap_err();

        assert!(err.contains("access_denied"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn short_timeout_fails_fast() {
        let runner = spawn_mock_runner();
        // The browser leg never fires: nothing ever hits the listener
        let open_browser = |_url: String| {};

        let started = std::time::Instant::now();
        let err = loopback_login_with_timeout(&runner, open_browser, Duration::from_millis(300))
            .await
            .unwrap_err();

        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(started.elapsed() < Duration::from_secs(5), "timeout took too long");
    }
}
