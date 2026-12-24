//! Typed error enum for [`super::Edition`] operations and its single canonical
//! conversion into [`crate::TxError`].
use std::fmt;

/// Typed failure returned by [`super::Edition`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionError {
    /// Understood filter with an invalid operand and a FHIR message id.
    InvalidFilter(&'static str, String),
    /// Filter property, operator, or value not understood/supported (maps to HTTP 422
    /// `not-supported` / `FILTER_NOT_UNDERSTOOD`).
    UnsupportedFilter(String),
    /// Request exceeded a cost or budget bound (maps to HTTP 422 `too-costly`).
    TooCostly(String),
    /// Request cancelled or timed out (maps to HTTP 503 `timeout`).
    Timeout(String),
    /// An interrupted ECL evaluation is a request failure, never a filter verdict.
    EclInterrupted(String),
    /// An ECL evaluation exceeded the configured ECL time limit (`ECL_TOO_COSTLY_TIME`).
    EclTimeLimit(String),
    /// Cyclic hierarchy detected during subsumption/closure (maps to HTTP 422 `not-supported`).
    CyclicHierarchy(String),
    /// Underlying SQLite I/O, corruption, or schema/format error (maps to HTTP 500 `exception`).
    Storage(String),
    /// Recoverable SQLITE_NOMEM. ECL treats this as a request budget failure.
    OutOfMemory(String),
    /// Valid request using an unsupported feature, unknown concept, or indeterminate
    /// operation (maps to HTTP 422 `not-supported`).
    Unsupported(String),
}

impl EditionError {
    pub fn as_str(&self) -> &str {
        match self {
            Self::InvalidFilter(_, s)
            | Self::UnsupportedFilter(s)
            | Self::TooCostly(s)
            | Self::Timeout(s)
            | Self::EclInterrupted(s)
            | Self::EclTimeLimit(s)
            | Self::CyclicHierarchy(s)
            | Self::OutOfMemory(s)
            | Self::Storage(s)
            | Self::Unsupported(s) => s,
        }
    }

    pub fn contains(&self, pat: &str) -> bool {
        self.as_str().contains(pat)
    }

    pub fn starts_with(&self, pat: &str) -> bool {
        self.as_str().starts_with(pat)
    }

    pub fn ends_with(&self, pat: &str) -> bool {
        self.as_str().ends_with(pat)
    }

    pub fn is_empty(&self) -> bool {
        self.as_str().is_empty()
    }

    pub(crate) fn timeout() -> Self {
        Self::Timeout("Terminology execution interrupted".to_owned())
    }

    pub(crate) fn storage(e: impl fmt::Display) -> Self {
        Self::Storage(e.to_string())
    }

    pub(crate) fn unsupported(e: impl fmt::Display) -> Self {
        Self::Unsupported(e.to_string())
    }

    pub(crate) fn unsupported_filter(e: impl Into<String>) -> Self {
        Self::UnsupportedFilter(e.into())
    }
}

impl fmt::Display for EditionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for EditionError {}

impl From<rusqlite::Error> for EditionError {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ffi::ErrorCode;
        match e.sqlite_error_code() {
            Some(ErrorCode::OperationInterrupted) => Self::timeout(),
            Some(ErrorCode::OutOfMemory) => Self::OutOfMemory(e.to_string()),
            _ => Self::Storage(e.to_string()),
        }
    }
}

impl From<EditionError> for crate::TxError {
    fn from(err: EditionError) -> Self {
        match err {
            EditionError::InvalidFilter(id, msg) => {
                Self::new(422, "invalid", msg).with_terminology("vs-invalid", id)
            }
            EditionError::UnsupportedFilter(msg) => {
                Self::unsupported(msg).with_terminology("vs-invalid", "FILTER_NOT_UNDERSTOOD")
            }
            EditionError::TooCostly(msg) => Self::new(422, "too-costly", msg),
            EditionError::EclInterrupted(msg) => Self::new(422, "too-costly", msg)
                .with_terminology("too-costly", "REQUEST_TOO_COSTLY_TIME"),
            EditionError::EclTimeLimit(msg) => Self::new(422, "too-costly", msg)
                .with_terminology("too-costly", "ECL_TOO_COSTLY_TIME"),
            EditionError::Timeout(msg) => {
                let text = if msg.is_empty() {
                    "Terminology execution interrupted".to_owned()
                } else {
                    msg
                };
                Self::new(503, "timeout", text)
            }
            EditionError::CyclicHierarchy(msg) => Self::unsupported(msg),
            EditionError::Storage(msg) | EditionError::OutOfMemory(msg) => {
                Self::new(500, "exception", msg)
            }
            EditionError::Unsupported(msg) => Self::unsupported(msg),
        }
    }
}

impl PartialEq<str> for EditionError {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for EditionError {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for EditionError {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TxError;

    #[test]
    fn maps_every_variant_to_expected_tx_error() {
        let e: TxError =
            EditionError::InvalidFilter("SNOMED_REFSET_NOT_CONCEPTS", "bad refset".into()).into();
        assert_eq!(e.status, 422);
        assert!(e.has_message_id("SNOMED_REFSET_NOT_CONCEPTS"));
        assert_eq!(e.code, "invalid");
        assert_eq!(e.message, "bad refset");
        assert!(e.outcome().to_string().contains("vs-invalid"));

        let e: TxError =
            EditionError::UnsupportedFilter("The filter \"x = y\" is not understood".into()).into();
        assert_eq!(e.status, 422);
        assert_eq!(e.code, "not-supported");
        assert!(e.has_message_id("FILTER_NOT_UNDERSTOOD"));

        let e: TxError = EditionError::TooCostly("budget exceeded".into()).into();
        assert_eq!(e.status, 422);
        assert_eq!(e.code, "too-costly");
        assert_eq!(e.message, "budget exceeded");

        let e: TxError = EditionError::Timeout("Terminology execution interrupted".into()).into();
        assert_eq!(e.status, 503);
        assert_eq!(e.code, "timeout");
        assert_eq!(e.message, "Terminology execution interrupted");

        let e: TxError = EditionError::Timeout(String::new()).into();
        assert_eq!(e.status, 503);
        assert_eq!(e.code, "timeout");
        assert_eq!(e.message, "Terminology execution interrupted");

        let e: TxError =
            EditionError::CyclicHierarchy("Cyclic hierarchy between 'a' and 'b'".into()).into();
        assert_eq!(e.status, 422);
        assert_eq!(e.code, "not-supported");
        assert_eq!(e.message, "Cyclic hierarchy between 'a' and 'b'");

        let e: TxError = EditionError::Storage("database disk image is malformed".into()).into();
        assert_eq!(e.status, 500);
        assert_eq!(e.code, "exception");

        let e: TxError = EditionError::Unsupported("Unsupported ECL".into()).into();
        assert_eq!(e.status, 422);
        assert_eq!(e.code, "not-supported");
    }

    #[test]
    fn maps_rusqlite_interrupt_to_timeout_and_other_to_storage() {
        let interrupted = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ffi::ErrorCode::OperationInterrupted,
                extended_code: std::num::NonZeroI32::new(rusqlite::ffi::SQLITE_INTERRUPT).unwrap(),
            },
            Some("interrupted".into()),
        );
        let mapped: EditionError = interrupted.into();
        assert!(matches!(mapped, EditionError::Timeout(_)));
        let tx: TxError = mapped.into();
        assert_eq!(tx.status, 503);
        assert_eq!(tx.code, "timeout");

        let corrupt = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ffi::ErrorCode::DatabaseCorrupt,
                extended_code: std::num::NonZeroI32::new(rusqlite::ffi::SQLITE_CORRUPT).unwrap(),
            },
            Some("database disk image is malformed".into()),
        );
        let mapped: EditionError = corrupt.into();
        assert!(matches!(mapped, EditionError::Storage(_)));
        let tx: TxError = mapped.into();
        assert_eq!(tx.status, 500);
        assert_eq!(tx.code, "exception");
    }
}
