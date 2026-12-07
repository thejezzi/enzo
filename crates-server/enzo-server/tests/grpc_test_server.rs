//! Thin re-export: the gRPC test server lives in the library
//! (`enzo_server::test_grpc`) so the standalone `enzo-test-grpc`
//! binary and these integration tests share one implementation.
pub use enzo_server::test_grpc::*;
