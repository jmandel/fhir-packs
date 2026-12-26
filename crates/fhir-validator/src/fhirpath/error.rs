//! Failures to parse, check or evaluate an expression.

/// A position in an expression, counting UTF-16 units from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub line: u32,
    pub column: u32,
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}, {}", self.line, self.column)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    /// The text of the Java exception.
    pub message: String,
    /// For what Java's engine throws itself: the message catalog id, or nothing if the message is not from the catalog.
    pub id: Option<&'static str>,
    pub location: Option<Location>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(message: impl Into<String>) -> Error {
        Error { message: message.into(), id: None, location: None }
    }

    /// A catalog message about a place in an expression, which Java appends to the text.
    pub fn at(id: &'static str, message: String, location: Option<Location>) -> Error {
        let place = match location {
            None => String::new(),
            Some(Location { line: 1, column }) => format!(" (@char {column})"),
            Some(Location { line, column }) => format!(" (@line {line} char {column})"),
        };
        Error { message: message + &place, id: Some(id), location }
    }

    pub fn coded(id: &'static str, message: String) -> Error {
        Error { message, id: Some(id), location: None }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Error {
        Error::new(message)
    }
}

impl From<super::regex::Error> for Error {
    fn from(e: super::regex::Error) -> Error {
        Error::new(e.to_string())
    }
}
