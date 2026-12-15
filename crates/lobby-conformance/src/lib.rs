//! Black-box conformance suite for Lobby Protocol v1 servers.
//!
//! Talks to any Lobby server strictly over HTTP and SSE and validates every JSON response and
//! known SSE event against `spec/generated/openapi.json`.

pub mod client;
pub mod core_slice;
pub mod schema;

/// The committed Lobby Protocol v1 OpenAPI 3.1 JSON specification.
pub const OPENAPI_JSON: &str = include_str!("../../../spec/generated/openapi.json");
