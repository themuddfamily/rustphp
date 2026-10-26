//! PHP-only LSP error type used by the shared PHP request handler.

#[derive(Debug, Clone)]
pub struct LspError {
    pub code: i32,
    pub message: String,
}

impl LspError {
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: lsp_server::ErrorCode::RequestFailed as i32,
            message: message.into(),
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: lsp_server::ErrorCode::InvalidParams as i32,
            message: message.into(),
        }
    }
}

pub type HResult<T> = Result<T, LspError>;
