//! Run the test OIDC provider standalone: PORT (default 8619) and ISSUER
//! (default http://127.0.0.1:{PORT}) env vars.

use pharago_test_oidc::router;

#[tokio::main]
async fn main() {
    env_logger::init();
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8619);
    let issuer = std::env::var("ISSUER").unwrap_or_else(|_| format!("http://127.0.0.1:{port}"));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap_or_else(|e| panic!("cannot bind 127.0.0.1:{port}: {e}"));
    log::info!("pharago-test-oidc serving issuer {issuer} on port {port}");
    axum::serve(listener, router(&issuer)).await.unwrap();
}
