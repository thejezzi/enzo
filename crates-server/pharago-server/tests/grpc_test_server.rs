//! Thin re-export: the gRPC test server lives in the library
//! (`pharago_server::test_grpc`) so the standalone `pharago-test-grpc`
//! binary and these integration tests share one implementation.
pub use pharago_server::test_grpc::*;
