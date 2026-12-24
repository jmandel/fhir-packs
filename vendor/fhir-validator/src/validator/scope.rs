//! Which resources and profile a check is about, as in Java's `ValidationContext`.

use super::node::El;
use crate::definitions::StructureDefinition;
use crate::message::ValidationMessage;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Why an element did not conform to profiles that a slicing expression asked about.
pub type SliceRecords = Rc<RefCell<Vec<(String, Vec<ValidationMessage>)>>>;

#[derive(Clone)]
pub struct Scope {
    pub resource: El,
    pub root: El,
    /// The Bundle or Parameters that holds the root resource, for resolving references.
    pub grouping: Option<El>,
    /// The profile that contains the content being validated.
    pub profile: Option<Arc<StructureDefinition>>,
    pub check_specials: bool,
    pub slice_records: Option<SliceRecords>,
    pub matchetype: bool,
}

impl Scope {
    pub fn new(resource: El) -> Scope {
        Scope {
            root: resource.clone(),
            resource,
            grouping: None,
            profile: None,
            check_specials: true,
            slice_records: None,
            matchetype: false,
        }
    }

    pub fn within(resource: El, root: El, grouping: Option<El>) -> Scope {
        Scope { root, grouping, ..Scope::new(resource) }
    }

    pub fn for_contained(&self, element: El) -> Scope {
        Scope {
            root: self.resource.clone(),
            resource: element,
            check_specials: true,
            slice_records: None,
            ..self.clone()
        }
    }

    pub fn for_entry(&self, element: El, grouping: Option<El>) -> Scope {
        Scope {
            root: element.clone(),
            resource: element,
            grouping,
            check_specials: true,
            slice_records: None,
            ..self.clone()
        }
    }

    pub fn for_profile(&self, profile: Arc<StructureDefinition>) -> Scope {
        Scope {
            profile: Some(profile),
            check_specials: true,
            slice_records: Some(self.slice_records.clone().unwrap_or_default()),
            ..self.clone()
        }
    }

    /// For the target of a reference, which has been or will be checked where it is.
    pub fn for_reference(&self, profile: Arc<StructureDefinition>, resource: El, external: bool) -> Scope {
        Scope {
            root: resource.clone(),
            resource,
            grouping: self.grouping.clone().filter(|_| !external),
            profile: Some(profile),
            check_specials: false,
            slice_records: None,
            matchetype: self.matchetype,
        }
    }

    pub fn for_slicing(&self) -> Scope {
        Scope { check_specials: false, slice_records: Some(Rc::default()), ..self.clone() }
    }
}
