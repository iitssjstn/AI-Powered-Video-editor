use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

#[derive(Debug)]
pub enum Error {
    Status(StatusCode, String),
    Internal(anyhow::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn bad(message: impl Into<String>) -> Error {
    Error::Status(StatusCode::UNPROCESSABLE_ENTITY, message.into())
}
pub fn missing(what: &str) -> Error {
    Error::Status(StatusCode::NOT_FOUND, format!("{what} niet gevonden"))
}
pub fn conflict(message: impl Into<String>) -> Error {
    Error::Status(StatusCode::CONFLICT, message.into())
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(_, m) => f.write_str(m),
            Self::Internal(e) => write!(f, "{e:#}"),
        }
    }
}
impl std::error::Error for Error {}

impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(e)
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Internal(e.into())
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Internal(e.into())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Internal(e.into())
    }
}
impl From<cutline_core::EditError> for Error {
    fn from(e: cutline_core::EditError) -> Self {
        bad(e.to_string())
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Status(s, m) => (s, m),
            Self::Internal(e) => {
                tracing::error!("{e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, "er ging intern iets mis; kijk in het logboek".into())
            }
        };
        (status, Json(json!({ "error": { "status": status.as_u16(), "message": message } }))).into_response()
    }
}
