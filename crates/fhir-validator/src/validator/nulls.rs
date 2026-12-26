//! What Java says where it fails because something is absent. The texts reach the user, for example in messages
//! about snapshots, and are what a run of Java ends with.

use super::Failure;

/// The class of what is validated.
pub(super) const ELEMENT: &str = "org.hl7.fhir.services.elementmodel.Element";

/// A call on nothing: `call` names the method, and `what` the variable, in quotes, or where it comes from.
pub(super) fn null_pointer(call: &str, what: &str) -> Failure {
    Failure::Exception(format!("Cannot invoke \"{call}\" because {what} is null"))
}

/// A call on what a method gave, which was nothing.
pub(super) fn null_result(call: &str, of: &str) -> Failure {
    null_pointer(call, &format!("the return value of \"{of}\""))
}
