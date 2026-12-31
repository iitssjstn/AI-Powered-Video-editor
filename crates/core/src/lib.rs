//! Pure timeline logic: the document model, the only way to change it (commands),
//! and the only definition of what a frame looks like (`eval`).

pub mod captions;
pub mod command;
pub mod effects;
pub mod eval;
pub mod model;
pub mod taste;
pub mod validate;

pub use command::{apply_all, Command, PlaceMode};
pub use model::*;
pub use validate::validate;

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum EditError {
    #[error("{0} '{1}' bestaat niet")]
    NotFound(&'static str, String),
    #[error("track '{0}' is vergrendeld")]
    Locked(String),
    #[error("{0}")]
    Invalid(String),
}

pub(crate) fn invalid<T>(message: impl Into<String>) -> Result<T, EditError> {
    Err(EditError::Invalid(message.into()))
}
