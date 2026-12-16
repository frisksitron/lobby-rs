//! REST error envelope re-exported from the generated OpenAPI contract.

pub use crate::generated::{ErrorBody, ErrorCode, ErrorDetail, ErrorEnvelope};

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
            retry_after_ms: None,
        }
    }
}
