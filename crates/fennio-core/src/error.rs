use std::{fmt, io, path::Path};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Stable codes. Add new ones at the end; never rename an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidInput,
    NotFound,
    AlreadyExists,
    PermissionDenied,
    /// The path is outside the folders this session may use.
    OutsideRoot,
    /// The path is one fennio never deletes or overwrites.
    ProtectedPath,
    ReadOnly,
    NotText,
    WrongKind,
    NoMatch,
    AmbiguousMatch,
    /// The file differs from what the caller last read.
    StaleFile,
    TooLarge,
    TooManyItems,
    Unsupported,
    Timeout,
    Storage,
    Io,
    NotBuilt,
}

impl ErrorCode {
    pub const ALL: &[ErrorCode] = &[
        Self::InvalidInput,
        Self::NotFound,
        Self::AlreadyExists,
        Self::PermissionDenied,
        Self::OutsideRoot,
        Self::ProtectedPath,
        Self::ReadOnly,
        Self::NotText,
        Self::WrongKind,
        Self::NoMatch,
        Self::AmbiguousMatch,
        Self::StaleFile,
        Self::TooLarge,
        Self::TooManyItems,
        Self::Unsupported,
        Self::Timeout,
        Self::Storage,
        Self::Io,
        Self::NotBuilt,
    ];

    /// Process exit code: 2 for bad usage, 3 for everything else.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::InvalidInput => 2,
            _ => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    /// What to do next, in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// True when the same call may succeed if repeated.
    #[serde(default)]
    pub retryable: bool,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            retryable: false,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    pub fn not_built(what: &str) -> Self {
        Self::new(ErrorCode::NotBuilt, format!("`{what}` is not built yet"))
    }

    /// An IO error with the path it happened on.
    pub fn io(path: &Path, error: &io::Error) -> Self {
        let shown = path.display();
        match error.kind() {
            io::ErrorKind::NotFound => {
                Self::new(ErrorCode::NotFound, format!("{shown} does not exist"))
                    .hint("Check the path, or use `find` to locate it.")
            }
            io::ErrorKind::PermissionDenied => Self::new(
                ErrorCode::PermissionDenied,
                format!("permission denied for {shown}"),
            ),
            io::ErrorKind::AlreadyExists => {
                Self::new(ErrorCode::AlreadyExists, format!("{shown} already exists"))
            }
            io::ErrorKind::NotADirectory => Self::new(
                ErrorCode::WrongKind,
                format!("{shown} is not a folder, or part of its path is a file"),
            ),
            _ => Self::new(ErrorCode::Io, format!("{shown}: {error}")),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let busy = matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        );
        let mapped = Self::new(ErrorCode::Storage, format!("fennio storage: {error}"));
        if busy { mapped.retryable() } else { mapped }
    }
}
