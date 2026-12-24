//! Offline views cannot delegate to network providers.
#![allow(unused_imports, unused_variables, unused_mut)]
//! Per-request remote provider state (HGVS, ecosystem federation, OCL) bundled behind one `Rc`.
use super::{CanonicalKey, View, procedural};
use crate::TxError;
use crate::ecosystem::{self, VirtualProvider};
use crate::fact::Fact;
use crate::field;
use crate::hgvs;
use crate::indexed::Indexed;
use crate::ocl::OclRemoteCs;
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct RemoteState {
    pub(super) hgvs_results: RefCell<HashMap<String, hgvs::Decision>>,
}
impl RemoteState {
    pub(super) fn new(ocl_enabled: bool) -> Self {
        Self::default()
    }
}
impl View {
    pub fn with_ecosystem_forwarded(mut self, forwarded: bool) -> Self {
        self
    }
}
impl View {
    pub(crate) fn ecosystem_problems(&self) -> Vec<(String, String)> {
        vec![]
    }
}
impl View {
    pub(crate) fn used_remote(&self) -> bool {
        false
    }
}
impl View {
    pub(crate) fn virtual_filter_error(
        &self,
        sys: &str,
        version: Option<&str>,
        code: &str,
    ) -> Option<String> {
        None
    }
}
impl View {
    pub(crate) fn virtual_not_found_reason(
        &self,
        sys: &str,
        version: Option<&str>,
        code: &str,
    ) -> Option<String> {
        None
    }
}
impl View {
    pub(crate) fn virtual_provider(&self, sys: &str, v: Option<&str>) -> Option<VirtualProvider> {
        None
    }
}
impl View {
    pub(crate) fn virtual_not_supported(
        &self,
        sys: &str,
        v: Option<&str>,
        operation: &str,
    ) -> Option<TxError> {
        None
    }
}
impl View {
    pub(super) fn resolve_virtual(
        &self,
        sys: &str,
        v: Option<&str>,
    ) -> Result<Option<VirtualProvider>, TxError> {
        Ok(None)
    }
}
impl View {
    pub(super) fn virtual_lookup(
        &self,
        vp: &VirtualProvider,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        Ok(None)
    }
}
impl View {
    pub(super) fn virtual_filter_matches(
        &self,
        vp: &VirtualProvider,
        code: &str,
        filters: &[Value],
    ) -> Result<bool, TxError> {
        Err(TxError::new(422, "not-supported", "offline".to_owned()))
    }
}
impl View {
    pub(crate) fn ocl_remote_cs(&self, sys: &str, v: Option<&str>) -> Option<OclRemoteCs> {
        None
    }
}
impl View {
    pub(super) fn resolve_ocl_resource(
        &self,
        kind: &str,
        url: &str,
        ver: Option<&str>,
    ) -> Result<Option<Arc<Indexed>>, TxError> {
        Ok(None)
    }
}
impl View {
    pub(super) fn ocl_discovered_resources(&self, kind: &str) -> &[Arc<Indexed>] {
        &[]
    }
}
impl View {
    pub(super) fn ocl_remote_lookup(
        &self,
        handle: &OclRemoteCs,
        code: &str,
    ) -> Result<Option<Fact>, TxError> {
        Ok(None)
    }
}
impl View {
    pub(super) fn hgvs_lookup(&self, code: &str) -> Result<Option<Fact>, TxError> {
        Ok(None)
    }
}
