//! Standalone gRPC reflection target for UI E2E: serves `test.v1.Echo`
//! (Unary / ServerStream / Slow) plus tonic-reflection from the same code the
//! integration tests use (`pharago_server::test_grpc`).
//!
//! `PORT` env var picks a fixed port (default: ephemeral). Runs until killed.

use std::future::pending;

#[tokio::main]
async fn main() {
    env_logger::init();
    let bind = match std::env::var("PORT") {
        Ok(p) => format!("127.0.0.1:{p}"),
        Err(_) => "127.0.0.1:0".to_string(),
    };
    let server = pharago_server::test_grpc::spawn_on(&bind).await;
    log::info!("pharago-test-grpc listening on {}", server.addr.trim_start_matches("http://"));
    pending::<()>().await;
}
