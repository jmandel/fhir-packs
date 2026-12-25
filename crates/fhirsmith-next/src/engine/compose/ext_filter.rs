//! Extended VCL filters (`of` / `prop in ValueSet`), filter list representation, and nested ValueSet compilation.
use super::super::*;
use super::{
    CompileOptions, CompileState, Definition, Node, canonical, compile, definition_for_import,
};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::engine) enum ResolvedExt {
    Edition {
        path: std::path::PathBuf,
        ids: Rc<crate::edition::Set>,
    },
    Codes {
        set: Rc<HashSet<String>>,
        negated: bool,
    },
}

pub(in crate::engine) enum OfSource {
    All,
    Codes(Vec<String>),
    ValueSet(Rc<Node>),
}

pub(in crate::engine) enum ExtFilterKind {
    Of(OfSource),
    PropIn { target: Rc<Node>, negated: bool },
}

pub(in crate::engine) struct ExtFilter {
    pub property: String,
    pub kind: ExtFilterKind,
    pub filter_index: usize,
    pub raw_op: String,
    pub raw_value: String,
    resolved: std::cell::RefCell<Option<(String, ResolvedExt)>>,
}

impl ExtFilter {
    pub(in crate::engine) fn new(
        property: String,
        kind: ExtFilterKind,
        filter_index: usize,
        raw_op: String,
        raw_value: String,
    ) -> Self {
        Self {
            property,
            kind,
            filter_index,
            raw_op,
            raw_value,
            resolved: std::cell::RefCell::new(None),
        }
    }

    pub(in crate::engine) fn child_node(&self) -> Option<&Rc<Node>> {
        match &self.kind {
            ExtFilterKind::Of(OfSource::ValueSet(n)) | ExtFilterKind::PropIn { target: n, .. } => {
                Some(n)
            }
            ExtFilterKind::Of(OfSource::All | OfSource::Codes(_)) => None,
        }
    }

    pub(in crate::engine) fn resolve(
        &self,
        view: &View,
        sys: &str,
        version: Option<&str>,
        missing: Option<&super::expand::MissingListed>,
    ) -> Tx<ResolvedExt> {
        let ver_key = version.unwrap_or("");
        if let Some((cached_ver, res)) = self.resolved.borrow().as_ref()
            && cached_ver == ver_key
        {
            return Ok(res.clone());
        }
        let convert = |r: crate::catalog::ExtEvalResult| match r {
            crate::catalog::ExtEvalResult::Edition { path, ids } => ResolvedExt::Edition {
                path,
                ids: Rc::new(ids),
            },
            crate::catalog::ExtEvalResult::Codes { set, negated } => ResolvedExt::Codes {
                set: Rc::new(set),
                negated,
            },
        };
        let outer_ed = view.native_edition_identity(sys, version)?;
        let res = match &self.kind {
            ExtFilterKind::Of(OfSource::All) => convert(view.eval_of_codes(
                sys,
                version,
                &self.property,
                &self.raw_op,
                &self.raw_value,
                None,
            )?),
            ExtFilterKind::Of(OfSource::Codes(codes)) => convert(view.eval_of_codes(
                sys,
                version,
                &self.property,
                &self.raw_op,
                &self.raw_value,
                Some(codes),
            )?),
            ExtFilterKind::Of(OfSource::ValueSet(child)) => {
                match super::expand::eval_node_for_ext_filter(child, outer_ed.as_ref(), missing)? {
                    super::expand::ExtNodeValues::EditionIds(src_ids) => {
                        if let Some((path, ids)) = view.eval_of_edition(
                            sys,
                            version,
                            &self.property,
                            &self.raw_op,
                            &self.raw_value,
                            crate::edition::EditionOfSource::Ids(&src_ids),
                        )? {
                            ResolvedExt::Edition {
                                path,
                                ids: Rc::new(ids),
                            }
                        } else {
                            let id_vec: Vec<crate::edition::Id> = src_ids.iter().collect();
                            let codes = view.edition_codes_of(sys, version, &id_vec)?;
                            convert(view.eval_of_codes(
                                sys,
                                version,
                                &self.property,
                                &self.raw_op,
                                &self.raw_value,
                                Some(&codes),
                            )?)
                        }
                    }
                    super::expand::ExtNodeValues::Members(members) => {
                        let codes: Vec<String> = members
                            .into_iter()
                            .filter(|(m_sys, _)| m_sys.is_empty() || m_sys == sys)
                            .map(|(_, code)| code)
                            .collect();
                        convert(view.eval_of_codes(
                            sys,
                            version,
                            &self.property,
                            &self.raw_op,
                            &self.raw_value,
                            Some(&codes),
                        )?)
                    }
                }
            }
            ExtFilterKind::PropIn { target, negated } => {
                match super::expand::eval_node_for_ext_filter(target, outer_ed.as_ref(), missing)? {
                    super::expand::ExtNodeValues::EditionIds(target_ids) => {
                        if let Some((path, ids)) = view.eval_prop_in_edition(
                            sys,
                            version,
                            &self.property,
                            &self.raw_op,
                            &self.raw_value,
                            &target_ids,
                            *negated,
                        )? {
                            ResolvedExt::Edition {
                                path,
                                ids: Rc::new(ids),
                            }
                        } else {
                            let id_vec: Vec<crate::edition::Id> = target_ids.iter().collect();
                            let codes = view.edition_codes_of(sys, version, &id_vec)?;
                            let members: Vec<(String, String)> =
                                codes.into_iter().map(|c| (sys.to_owned(), c)).collect();
                            if matches!(self.property.as_str(), "concept" | "code") {
                                let set: HashSet<String> = members
                                    .into_iter()
                                    .filter(|(s, _)| s.is_empty() || s == sys)
                                    .map(|(_, c)| c)
                                    .collect();
                                ResolvedExt::Codes {
                                    set: Rc::new(set),
                                    negated: *negated,
                                }
                            } else {
                                convert(view.eval_prop_in_members(
                                    sys,
                                    version,
                                    &self.property,
                                    &self.raw_op,
                                    &self.raw_value,
                                    &members,
                                    *negated,
                                )?)
                            }
                        }
                    }
                    super::expand::ExtNodeValues::Members(members) => {
                        if matches!(self.property.as_str(), "concept" | "code") {
                            let set: HashSet<String> = members
                                .into_iter()
                                .filter(|(s, _)| s.is_empty() || s == sys)
                                .map(|(_, c)| c)
                                .collect();
                            ResolvedExt::Codes {
                                set: Rc::new(set),
                                negated: *negated,
                            }
                        } else {
                            convert(view.eval_prop_in_members(
                                sys,
                                version,
                                &self.property,
                                &self.raw_op,
                                &self.raw_value,
                                &members,
                                *negated,
                            )?)
                        }
                    }
                }
            }
        };
        *self.resolved.borrow_mut() = Some((ver_key.to_owned(), res.clone()));
        Ok(res)
    }
}

/// The filters of one include. The ordinary FHIR filters, which the providers take as
/// `&[Value]`, are reachable only through `fhir_only` (none when an extended filter is
/// present) or a `match` on `plan` that names the extended case, so no caller can take them
/// for all of the include's filters by mistake.
pub(in crate::engine) mod filter_list {
    use super::ExtFilter;
    use serde_json::Value;

    #[derive(Default)]
    pub(in crate::engine) struct Filters {
        /// the ordinary filters, in compose order
        fhir: Vec<Value>,
        /// the position of each in the include's `filter` list
        fhir_index: Vec<usize>,
        /// `of` and property in a value set, each with its position (`filter_index`)
        ext: Vec<ExtFilter>,
    }

    /// One filter as the compose lists it.
    pub(in crate::engine) enum Filter<'a> {
        /// an ordinary filter and its position in the include's `filter` list
        Fhir(usize, &'a Value),
        Ext(&'a ExtFilter),
    }

    /// What an include's filters select from its code system.
    pub(in crate::engine) enum FilterPlan<'a> {
        /// no filter of any kind: the whole code system
        Whole,
        /// ordinary filters only (at least one)
        Fhir(&'a [Value]),
        /// at least one `of` or property-in-value-set filter, and the ordinary filters
        /// (maybe none), all of which a code must pass
        Extended {
            fhir: &'a [Value],
            ext: &'a [ExtFilter],
        },
    }

    impl Filters {
        pub(in crate::engine) fn push_fhir(&mut self, index: usize, filter: Value) {
            self.fhir.push(filter);
            self.fhir_index.push(index);
        }
        pub(in crate::engine) fn push_ext(&mut self, filter: ExtFilter) {
            self.ext.push(filter);
        }
        pub(in crate::engine) fn plan(&self) -> FilterPlan<'_> {
            match (self.fhir.is_empty(), self.ext.is_empty()) {
                (true, true) => FilterPlan::Whole,
                (false, true) => FilterPlan::Fhir(&self.fhir),
                (_, false) => FilterPlan::Extended {
                    fhir: &self.fhir,
                    ext: &self.ext,
                },
            }
        }
        /// The ordinary filters when they are all the include's filters (empty for none);
        /// `None` when an extended filter is present.
        pub(in crate::engine) fn fhir_only(&self) -> Option<&[Value]> {
            self.ext.is_empty().then_some(self.fhir.as_slice())
        }
        /// No filter of any kind.
        pub(in crate::engine) fn is_empty(&self) -> bool {
            self.fhir.is_empty() && self.ext.is_empty()
        }
        /// The number of filters of every kind.
        pub(in crate::engine) fn len(&self) -> usize {
            self.fhir.len() + self.ext.len()
        }
        /// Both parts, for code that applies the ordinary filters and then each extended
        /// one on its own (the extended part must not be dropped: see `plan`).
        pub(in crate::engine) fn split(&self) -> (&[Value], &[ExtFilter]) {
            match self.plan() {
                FilterPlan::Whole => (&[], &[]),
                FilterPlan::Fhir(fhir) => (fhir, &[]),
                FilterPlan::Extended { fhir, ext } => (fhir, ext),
            }
        }
        /// The extended filters alone (their value sets, their resolution).
        pub(in crate::engine) fn ext(&self) -> &[ExtFilter] {
            &self.ext
        }
        /// Every filter in compose order.
        pub(in crate::engine) fn iter(&self) -> impl Iterator<Item = Filter<'_>> {
            let mut fhir = self.fhir_index.iter().copied().zip(&self.fhir).peekable();
            let mut ext = self.ext.iter().peekable();
            std::iter::from_fn(move || match (fhir.peek(), ext.peek()) {
                (Some((i, _)), Some(e)) if e.filter_index < *i => ext.next().map(Filter::Ext),
                (Some(_), _) => fhir.next().map(|(i, f)| Filter::Fhir(i, f)),
                (None, _) => ext.next().map(Filter::Ext),
            })
        }
    }
}

pub(super) fn looks_like_vs_uri(value: &str, container: &Value) -> bool {
    if crate::vcl::implicit_expression(value).is_some() {
        return true;
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        let head = value.split('?').next().unwrap_or(value);
        return !head.contains(',') && !head.chars().any(char::is_whitespace);
    }
    if value.starts_with("urn:") {
        return !value.contains(',') && !value.chars().any(char::is_whitespace);
    }
    if let Some(id) = value.strip_prefix('#') {
        return list(container, "contained")
            .iter()
            .any(|r| r["resourceType"] == "ValueSet" && r["id"] == id);
    }
    false
}

pub(super) fn is_prop_in_vs_filter(
    view: &View,
    system: Option<&str>,
    version: Option<&str>,
    f: &Value,
    container: &Value,
    from_vcl: bool,
) -> bool {
    let (Some(prop), Some(op), Some(val)) =
        (field(f, "property"), field(f, "op"), field(f, "value"))
    else {
        return false;
    };
    if (!from_vcl && matches!(prop, "concept" | "code")) || !matches!(op, "in" | "not-in") {
        return false;
    }
    if crate::vcl::implicit_expression(val).is_some() {
        return true;
    }
    if !looks_like_vs_uri(val, container) {
        return false;
    }
    if definition(view, val, None, container).is_ok() {
        return true;
    }
    (val.starts_with("http://") || val.starts_with("https://") || val.starts_with("urn:"))
        && !system.is_some_and(|s| view.is_uri_property(s, version, prop))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_nested_vs(
    view: &View,
    uri: &str,
    container: &Value,
    path: &mut Vec<String>,
    layers: &[String],
    state: &mut CompileState,
    options: CompileOptions<'_>,
    expression: &str,
    validation: bool,
) -> Tx<Rc<Node>> {
    let rule = (!uri.contains('|') && !uri.starts_with('#'))
        .then(|| view.unversioned_rule(uri))
        .flatten();
    let default_version = rule.map(|(_, version)| version);
    let r = definition_for_import(
        view,
        uri,
        default_version,
        container,
        options.inline_only_root,
    )
    .map_err(|e| {
        if !validation && e.code == "not-found" && !uri.starts_with('#') {
            return match uri.split_once('|') {
                Some((url, version)) => TxError::new(
                    422,
                    "not-found",
                    format!("Unable to find included value set '{url}' version '{version}'"),
                )
                .with_terminology("not-found", "VS_EXP_IMPORT_UNK_PINNED"),
                None => TxError::new(
                    422,
                    "not-found",
                    format!("Unable to find included value set '{uri}'"),
                )
                .with_terminology("unknown", "VS_EXP_IMPORT_UNK"),
            };
        }
        if validation && e.code == "not-found" {
            return e.with_expression(expression.to_owned());
        }
        TxError::new(
            e.status,
            &e.code,
            format!("{expression} {uri}: {}", e.message),
        )
    })?;
    let ident = if uri.starts_with('#') {
        format!("{}{uri}", canonical(container).unwrap_or_default())
    } else {
        canonical(&r).unwrap_or_else(|| uri.to_owned())
    };
    if path.contains(&ident) {
        let message = format!(
            "Found a circularity pointing to {ident} processing ValueSet with pathway [{}]",
            path.join(", ")
        );
        return Err(TxError::new(400, "processing", message)
            .with_terminology("vs-invalid", "VALUESET_CIRCULAR_REFERENCE"));
    }
    let cachekey = (ident.clone(), layers.to_vec());
    if let Some(n) = state.memo.get(&cachekey) {
        return Ok(Rc::clone(n));
    }
    path.push(ident);
    let mut n = compile(
        view,
        &r,
        if uri.starts_with('#') { container } else { &r },
        path,
        layers,
        state,
        CompileOptions {
            is_root: false,
            ..options
        },
    )?;
    if uri.starts_with('#')
        && let Some(node) = Rc::get_mut(&mut n)
    {
        node.canonical = None;
    }
    path.pop();
    state.memo.insert(cachekey, n.clone());
    Ok(n)
}

/// Maximum nesting depth of R6 `compose.include.filter.filter` (and `exclude.filter.filter`).
const MAX_NESTED_FILTER_DEPTH: usize = 32;

/// Iterative depth check for nested `filter.filter` trees so adversarial deep JSON never
/// consumes call stack before being rejected.
fn nested_filter_tree_depth(sub_filters: &[Value]) -> usize {
    let mut max_depth = 1usize;
    let mut stack: Vec<(&Value, usize)> = sub_filters.iter().map(|f| (f, 1)).collect();
    while let Some((node, depth)) = stack.pop() {
        if depth > max_depth {
            max_depth = depth;
        }
        if max_depth > MAX_NESTED_FILTER_DEPTH {
            return max_depth;
        }
        if let Some(children) = node.get("filter").and_then(Value::as_array) {
            for child in children {
                stack.push((child, depth + 1));
            }
        }
    }
    max_depth
}

/// Compile an R6 nested `compose.include.filter.filter` (or `exclude.filter.filter`) list
/// (`vsd-13`) as an implicit ValueSet over the enclosing clause's `(system, version)`,
/// preserving `path` for depth and circularity guards and `container` for `#contained`
/// ValueSet references inside nested sub-filters.
#[allow(clippy::too_many_arguments)]
pub(super) fn compile_nested_filter_vs(
    view: &View,
    system: &str,
    declared_version: Option<&str>,
    sub_filters: &[Value],
    container: &Value,
    path: &mut Vec<String>,
    layers: &[String],
    state: &mut CompileState,
    options: CompileOptions<'_>,
    expression: &str,
) -> Tx<Rc<Node>> {
    let current_nested = path
        .iter()
        .filter(|s| s.starts_with("(nested-filter:"))
        .count();
    let subtree_depth = nested_filter_tree_depth(sub_filters);
    if current_nested + subtree_depth > MAX_NESTED_FILTER_DEPTH {
        return Err(TxError::new(
            400,
            "invalid",
            format!(
                "Nested compose filter exceeds maximum depth of {MAX_NESTED_FILTER_DEPTH} levels"
            ),
        )
        .with_terminology("vs-invalid", "VS_FILTER_TOO_DEEP")
        .with_expression(expression.to_owned()));
    }
    let mut include = serde_json::Map::new();
    include.insert("system".into(), Value::String(system.to_owned()));
    if let Some(version) = declared_version {
        include.insert("version".into(), Value::String(version.to_owned()));
    }
    include.insert("filter".into(), Value::Array(sub_filters.to_vec()));
    let synthetic = Definition::Inline(Arc::new(json!({
        "resourceType": "ValueSet",
        "status": "draft",
        "compose": {
            "include": [Value::Object(include)]
        }
    })));
    let step = format!("(nested-filter:{expression}:{})", path.len());
    path.push(step);
    let result = compile(
        view,
        &synthetic,
        container,
        path,
        layers,
        state,
        CompileOptions {
            is_root: false,
            ..options
        },
    );
    path.pop();
    result
}
