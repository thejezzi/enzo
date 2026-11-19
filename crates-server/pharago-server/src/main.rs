use pharago_server::router;

#[tokio::main]
async fn main() {
    env_logger::init();
    let port: u16 = std::env::var("PHARAGO_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(24080);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("failed to bind");
    log::info!(
        "pharago-server listening on http://{}",
        listener.local_addr().unwrap()
    );
    axum::serve(listener, router()).await.unwrap();
}
