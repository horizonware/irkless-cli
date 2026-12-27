//! Typed refusals of the engine. The code string is the cross-port contract
//! (fixture `expected.error`); messages are for humans and not compared.

use std::fmt;

/// Stable refusal codes, named as the reference (`errors.ts`) names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorCode {
    // dates / arguments
    InvalidDate,
    InvalidArgument,
    // rule syntax and vocabulary
    Malformed,
    MissingFreq,
    UnsupportedFreq,
    UnsupportedPart,
    PartNotAllowed,
    DuplicatePart,
    InvalidValue,
    InvalidCombination,
    // expansion guards
    Unbounded,
    IterationLimit,
}

impl ErrorCode {
    /// The contract string (`invalidDate`, `partNotAllowed`, …).
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidDate => "invalidDate",
            Self::InvalidArgument => "invalidArgument",
            Self::Malformed => "malformed",
            Self::MissingFreq => "missingFreq",
            Self::UnsupportedFreq => "unsupportedFreq",
            Self::UnsupportedPart => "unsupportedPart",
            Self::PartNotAllowed => "partNotAllowed",
            Self::DuplicatePart => "duplicatePart",
            Self::InvalidValue => "invalidValue",
            Self::InvalidCombination => "invalidCombination",
            Self::Unbounded => "unbounded",
            Self::IterationLimit => "iterationLimit",
        }
    }
}

/// A refusal: the stable [`ErrorCode`] plus a human message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecurrenceError {
    pub(crate) code: ErrorCode,
    pub(crate) message: String,
}

impl RecurrenceError {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for RecurrenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for RecurrenceError {}

pub(crate) type Result<T> = std::result::Result<T, RecurrenceError>;

/// Shorthand for an `Err` with `code`.
pub(super) fn bad<T>(code: ErrorCode, message: impl Into<String>) -> Result<T> {
    Err(RecurrenceError::new(code, message))
}
