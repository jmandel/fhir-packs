//! FHIR R4/R5 XML wire format codec (`application/fhir+xml`).
//!
//! Converts between canonical FHIR JSON (`serde_json::Value`) and FHIR XML (RFC/XSD-ordered
//! elements in the `http://hl7.org/fhir` namespace) for all terminology server resources,
//! backbone elements, and complex datatypes.
//!
//! Key FHIR XML rules enforced:
//! - Root namespace `xmlns="http://hl7.org/fhir"` and XML declaration
//!   `<?xml version="1.0" encoding="UTF-8"?>`.
//! - Strict FHIR R4/R5 element ordering for all resources, backbone elements, and datatypes.
//! - `Resource.id` as child element `<id value="..."/>`; `Element.id` (on complex types,
//!   backbone elements, datatypes, and primitive extensions) as XML attribute `id="..."`;
//!   `Extension.url` as XML attribute `url="..."`.
//! - Primitives as `<name value="..."/>` with `_field` extensions merged onto the same element
//!   (including extension-only primitives without `value`, and index-aligned primitive arrays
//!   with JSON `null` placeholders).
//! - Choice types (`value[x]`, `source[x]`, `target[x]`, `sourceScope[x]`, `targetScope[x]`,
//!   `versionAlgorithm[x]`, etc.) mapped to concrete typed elements.
//! - `Narrative.div` serialized as raw XHTML (`xmlns="http://www.w3.org/1999/xhtml"`) after
//!   well-formedness validation, and extracted verbatim on parse.
//! - Strict XML validation via `roxmltree` (rejecting DTDs/DOCTYPE, malformed XML, wrong
//!   namespaces, unexpected character data, illegal XML 1.0 control characters, excessive
//!   nesting, duplicate singletons, and invalid primitive lexicals).

mod read;
mod schema;
mod write;

#[cfg(test)]
mod tests;

pub use read::from_xml;
pub use write::to_xml;

use std::fmt;

pub const FHIR_NS: &str = "http://hl7.org/fhir";
pub const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const MAX_DEPTH: usize = 128;

/// Error returned when converting between FHIR JSON and FHIR XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    pub message: String,
}

impl XmlError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for XmlError {}
