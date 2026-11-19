use pharago_server::router;

#[tokio::main]
async fn main() {
    env_logger::init();
    let port: u16 =
        std::env::var("PHARAGO_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(24080);
    let listener =
        tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("failed to bind");
    log::info!(
        "pharago-server listening on http://{} (auth {})",
        listener.local_addr().unwrap(),
        if std::env::var("PHARAGO_AUTH").map(|v| v == "0").unwrap_or(false) {
            "disabled"
        } else {
            "enabled"
        }
    );
    axum::serve(listener, router().await).await.unwrap();
}
