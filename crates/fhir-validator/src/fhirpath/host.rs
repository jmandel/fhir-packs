//! What the engine asks of the application it runs in.

use super::error::{Error, Result};
use super::item::Item;
use super::kept::Kept;
use super::types::TypeDetails;
use crate::msg;

/// Why a constant is being looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstantMode {
    /// Written as `%name`; the name is given without the `%`.
    Explicit,
    /// A name at the start of an expression that is checked without a context.
    NoContext,
    /// Any name at the start of an expression, before content is searched for it.
    ImplicitBefore,
    /// A name at the start of an expression that content does not have.
    ImplicitAfter,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Identifier {
    pub system: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Coding {
    pub system: Option<String>,
    pub version: Option<String>,
    pub code: Option<String>,
    pub display: Option<String>,
    /// The code as it is in the content, if Java reads it without the spaces around it.
    pub written: Option<String>,
    /// Whether there is an element for the system or the code that has only an id or extensions.
    pub hollow_system: bool,
    pub hollow_code: bool,
}

/// Something to look for in a value set.
#[derive(Debug, Clone, PartialEq)]
pub enum Coded {
    /// A code whose system has to be worked out from the value set.
    Code(String),
    Coding(Coding),
    Concept { codings: Vec<Coding>, text: Option<String> },
}

/// Why a code could not be validated, where the reason decides the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeProblem {
    /// It needed a terminology server, and the options do not allow one.
    BlockedByOptions,
    /// The server could not be used.
    Infrastructure,
    CodeSystemUnsupported,
    InternalError,
    TooCostly,
    ValueSetUnknown,
    Other,
}

/// The outcome of validating a code against a value set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CodeResult {
    pub ok: bool,
    pub problem: Option<CodeProblem>,
    pub message: Option<String>,
    /// Code systems that could not be found were needed to decide.
    pub has_unknown_systems: bool,
}

/// Services for one evaluation or check. The application context that Java passes to every call is
/// the implementor itself.
pub trait Host {
    /// Whether Java's engine has any services here. Some things need them, and fail without.
    fn is_there(&self) -> bool {
        true
    }

    /// Whether names that content does not have should be offered to [`Host::constant`].
    fn has_context(&self) -> bool {
        false
    }

    fn constant(&self, name: &str, mode: ConstantMode) -> Result<Vec<Item>> {
        let _ = mode;
        unknown_constant(name)
    }

    /// The type of a constant; `None` if there is no such constant.
    fn constant_type(&self, name: &str, mode: ConstantMode) -> Result<Option<TypeDetails>> {
        let _ = mode;
        unknown_constant(name)
    }

    /// Where the values of parts that only depend on the resource are kept from one evaluation to the next. Without it they are
    /// kept during an evaluation.
    fn kept(&self) -> Option<&Kept> {
        None
    }

    /// Offers what `trace()` was given. If this returns true, the engine does not log it.
    fn log(&self, name: &str, items: &[Item]) -> bool {
        let _ = (name, items);
        false
    }

    /// Fewest and most parameters of a function, if the host provides it.
    fn function(&self, name: &str) -> Option<(usize, usize)> {
        let _ = name;
        None
    }

    fn check_function(
        &self,
        name: &str,
        focus: &TypeDetails,
        parameters: &[TypeDetails],
    ) -> Result<TypeDetails> {
        let _ = (focus, parameters);
        Err(Error::new(format!("Not implemented: checking the function {name}")))
    }

    fn execute_function(
        &self,
        name: &str,
        focus: &[Item],
        parameters: &[Vec<Item>],
    ) -> Result<Vec<Item>> {
        let _ = (focus, parameters);
        Err(Error::new(format!("Not implemented: the function {name}")))
    }

    /// Whether a host function's parameter is the name of a type.
    fn is_type_parameter(&self, function: &str, index: usize) -> bool {
        let _ = (function, index);
        false
    }

    /// Finds what a reference points to. Failures count as not found.
    fn resolve_reference(
        &self,
        url: Option<&str>,
        identifier: Option<&Identifier>,
        from: &Item,
    ) -> Result<Option<Item>> {
        let _ = (url, identifier, from);
        Err(Error::new("Not implemented: resolving references"))
    }

    /// The resource an item is in, if the host can tell better than by the evaluation's root.
    fn containing_resource(&self, item: &Item) -> Option<Item> {
        let _ = item;
        None
    }

    /// The coding that a `code` in the content stands for, if its definition has a required value set that says so.
    fn coding_of_code(&self, item: &Item) -> Result<Option<Coding>> {
        let _ = item;
        Ok(None)
    }

    fn conforms_to(&self, item: &Item, url: &str) -> Result<bool> {
        let _ = (item, url);
        Err(Error::new("Not implemented: conformsTo()"))
    }

    /// Whether a value set can be found.
    fn has_value_set(&self, url: &str) -> Result<bool> {
        let _ = url;
        Err(Error::new("Not implemented: finding value sets"))
    }

    /// Validates against a value set that [`Host::has_value_set`] found.
    fn validate_code(&self, code: &Coded, value_set: &str) -> Result<Option<CodeResult>> {
        let _ = (code, value_set);
        Err(Error::new("Not implemented: validating codes"))
    }
}

fn unknown_constant<T>(name: &str) -> Result<T> {
    Err(Error::coded("FHIRPATH_UNKNOWN_CONSTANT", msg!("FHIRPATH_UNKNOWN_CONSTANT", name)))
}

/// A host that provides nothing.
pub struct NoHost;

impl Host for NoHost {
    fn is_there(&self) -> bool {
        false
    }
}
