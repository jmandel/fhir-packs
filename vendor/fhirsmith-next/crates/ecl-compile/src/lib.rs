//! SNOMED CT Expression Constraint Language (ECL 2.2) compiled to a FHIR ValueSet.
//!
//! [`compile`] is a pure function of the text: no edition, no I/O, no state. Its answer is a
//! portable ValueSet whose compose says what the expression selects, as includes and excludes
//! of `http://snomed.info/sct` with the standard SNOMED CT filters, combined through contained
//! value sets; what those filters cannot say is a standard `constraint` filter holding the
//! smallest ECL that says it, in canonical brief syntax (docs/ecl.md in the repository has the
//! construct-by-construct table).
//! Equal expressions up to whitespace, comments, terms, letter case of keywords and brief or
//! long syntax compile to equal value sets, and compiling is deterministic.
//!
//! [`parse`] gives the syntax tree alone.
pub mod ast;
mod parse;
mod print;
mod tree;

pub use parse::{MAX_DEPTH, MAX_LENGTH, MAX_TERMS};

/// The dialect aliases of the ECL specification's appendix, as FHIRsmith lists them
/// (tx/cs/cs-snomed.js ECL_DIALECT_ALIASES): alias, language reference set.
pub const DIALECT_ALIASES: &[(&str, &str)] = &[
    ("en-us", "900000000000509007"),
    ("en-gb", "900000000000508004"),
    ("en-au", "32570271000036106"),
    ("en-ca", "19491000087109"),
    ("en-nz", "271000210107"),
    ("en-ie", "21000220103"),
    ("fr-ca", "20581000087109"),
    ("fr-be", "21000172104"),
    ("nl-be", "31000172101"),
    ("nl-nl", "31000146106"),
    ("es-es", "448879004"),
    ("sv-se", "46011000052107"),
    ("da-dk", "554461000005103"),
];

/// The SNOMED CT system the compiled includes name.
pub const SNOMED: &str = "http://snomed.info/sct";

/// Why an expression does not compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    /// the character (0-based) where the problem was found
    pub position: usize,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// not ECL: the message says what was expected and what was found
    Syntax,
    /// nesting, number of terms or length over the limits
    Limit,
    /// ECL, but its answer is not a set of concepts (reference set rows)
    Unsupported,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            ErrorKind::Syntax => write!(
                f,
                "syntax error at position {}: {}",
                self.position, self.message
            ),
            ErrorKind::Limit | ErrorKind::Unsupported => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}

/// The syntax tree of an expression constraint.
pub fn parse(text: &str) -> Result<ast::Expr, Error> {
    parse::parse(text)
}

/// The ValueSet (JSON) an expression constraint selects.
pub fn compile(text: &str) -> Result<serde_json::Value, Error> {
    compile_ast(&parse(text)?)
}

/// The ValueSet (JSON) a parsed expression constraint selects.
pub fn compile_ast(e: &ast::Expr) -> Result<serde_json::Value, Error> {
    let node = tree::Compiler.expr(e)?;
    Ok(tree::Writer::new().value_set(node))
}

#[cfg(test)]
mod tests;
