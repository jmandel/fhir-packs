//! ViewDefinition of SQL on FHIR, as in Java's `ViewDefinitionValidator`: whether its expressions work on
//! the resource, and what columns they make.
//!
//! [`source`] checks the older form of ViewDefinition, a logical model, as another class of Java does.

mod columns;
mod source;

use crate::characters::unit;
use crate::context::Context;
use crate::fhirpath::host::{ConstantMode, Host};
use crate::fhirpath::node::{Constant, Kind};
use crate::fhirpath::types::Status;
use crate::fhirpath::{Checked, Engine, Expression, TypeDetails};
use crate::validator::extension::release_name;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Failure, Result, Validator};
use crate::{hint, rule, version, warning};
use columns::{family, is_simple, Column};
use std::rc::Rc;
use std::sync::Arc;

const RULE: &str = "business-rule";

/// What a view's expressions can use: its constants, and functions for keys.
struct ViewHost {
    /// The constants with their types.
    constants: Vec<(String, String)>,
}

impl Host for ViewHost {
    fn has_context(&self) -> bool {
        true
    }

    fn constant_type(&self, name: &str, mode: ConstantMode) -> crate::fhirpath::Result<Option<TypeDetails>> {
        if mode != ConstantMode::Explicit {
            return Ok(None);
        }
        if name == "rowIndex" {
            return Ok(Some(TypeDetails::singleton("integer")));
        }
        let found = self.constants.iter().find(|(n, _)| n == name);
        Ok(found.map(|(_, t)| TypeDetails::singleton(t)))
    }

    fn function(&self, name: &str) -> Option<(usize, usize)> {
        match name {
            "getResourceKey" => Some((0, 0)),
            "getReferenceKey" => Some((0, 1)),
            _ => None,
        }
    }

    fn check_function(&self, _: &str, _: &TypeDetails, _: &[TypeDetails]) -> crate::fhirpath::Result<TypeDetails> {
        Ok(TypeDetails::singleton("string"))
    }

    fn is_type_parameter(&self, function: &str, _: usize) -> bool {
        function == "getReferenceKey"
    }
}

/// One version of FHIR that a view is for.
struct Release {
    engine: Engine,
    /// Says which version a message is about, if there are several.
    note: String,
    /// Columns are described by the first version, and only checked by the others.
    is_first: bool,
}

struct View<'a> {
    validator: &'a Validator,
    host: ViewHost,
    resource: String,
}

/// Whether a name can be used in SQL.
fn is_valid_name(name: &str) -> bool {
    let fits = |(i, c): (usize, char)| unit::is_alphabetic_or_digit(c) || (i > 0 && c == '_');
    name.chars().enumerate().all(fits)
}

impl Validator {
    pub(super) fn check_view_definition(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let name = el.text("name");
        if warning!(m, RULE, path, el.has_child("name"), "VIEWDEFINITION_SHOULD_HAVE_NAME") {
            let valid = name.as_deref().is_none_or(is_valid_name);
            warning!(m, RULE, path, valid, "VIEWDEFINITION_NAME_INVALID", "view", name);
        }
        let own = &self.context.version;
        let mut contexts: Vec<Arc<Context>> = Vec::new();
        let mut ok = true;
        let mut is_known = true;
        for (i, v) in el.children_named("fhirVersion").into_iter().enumerate() {
            // Java ends if a version has no value, is none, or cannot be loaded.
            let Some(stated) = v.primitive_value().filter(|v| !v.is_empty()) else { continue };
            if stated == *own {
                contexts.push(self.context.clone());
                continue;
            }
            let place = path.push(&self.context, v, Some(i), None, None);
            // The label has to be valid, too, though only the release matters.
            let release = version::maj_min(version::fix_special(&stated)).filter(|_| version::core_package(&stated).is_some());
            let Some(release) = release else {
                // Own text: Java has no message for this.
                ok &= rule!(m, "invalid", &place, false, &format!("'{stated}' is not a version of FHIR"));
                continue;
            };
            match self.context_of_version(&release) {
                Ok(context) => contexts.push(context),
                Err(Failure::Exception(_)) => {
                    // Own text: Java has no message for this.
                    let text = format!("The definitions of FHIR {release} are not available, so this is not checked for that version");
                    warning!(m, RULE, &place, false, &text);
                    is_known = false;
                }
                Err(e) => return Err(e),
            }
        }
        if contexts.is_empty() {
            if !is_known {
                return Ok(ok);
            }
            contexts.push(self.context.clone());
        }
        let Some(resource) = el.text("resource") else { return Ok(false) };
        let known = self.context.is_resource_name(&resource);
        if !rule!(m, RULE, path, known, "VIEWDEFINITION_UNKNOWN_RESOURCE", &resource) {
            // JAVA-BUG(errors-that-do-not-count): this does not count. Right would be that it does.
            return Ok(ok);
        }
        let push = |name: &str| -> Vec<(El, Rc<Path>)> {
            let list = el.children_named(name).into_iter().enumerate();
            list.map(|(i, e)| (e.clone(), path.push(&self.context, e, Some(i), None, None))).collect()
        };
        let mut constants = Vec::new();
        for (constant, place) in push("constant") {
            let name = constant.text("name");
            let valid = name.as_deref().is_none_or(is_valid_name);
            warning!(m, RULE, &place, valid, "VIEWDEFINITION_NAME_INVALID", "constant", &name);
            if let (Some(name), Some(value)) = (name, constant.child("value")) {
                constants.push((name, value.fhir_type(&self.context)));
            }
        }
        let view = View { validator: self, host: ViewHost { constants }, resource };
        let count = contexts.len();
        let mut columns = Vec::new();
        for (i, context) in contexts.into_iter().enumerate() {
            let note = match count {
                1 => String::new(),
                _ => format!(" for version {}", release_name(&context.version)),
            };
            let mut engine = Engine::new(context);
            engine.settings.sql_on_fhir_warnings = true;
            let release = Release { engine, note, is_first: i == 0 };
            for (el, place) in push("where") {
                ok &= view.check_where(m, &release, &el, &place);
            }
            let focus = TypeDetails::singleton(&view.resource);
            for (el, place) in push("select") {
                ok &= view.check_select(m, &release, &el, &place, &focus, &mut columns);
            }
        }
        Ok(ok)
    }
}

impl View<'_> {
    fn push(&self, path: &Rc<Path>, el: &El, index: Option<usize>) -> Rc<Path> {
        path.push(&self.validator.context, el.clone(), index, None, None)
    }

    fn parse(&self, m: &mut Messages, r: &Release, source: &str, path: &Rc<Path>) -> Option<Expression> {
        match self.validator.caught(r.engine.parse(source, &self.host)) {
            Ok(e) => Some(e),
            Err(e) => {
                rule!(m, "exception", path, false, "VIEWDEFINITION_PATH_ERROR", e, "");
                None
            }
        }
    }

    /// Parses the path of a column or condition, unless it is known that this fails.
    fn parse_once(&self, m: &mut Messages, r: &Release, el: &El, source: &str, path: &Rc<Path>) -> Option<Expression> {
        // JAVA-BUG(path-of-a-view-reported-once): what is wrong with the path is said for the first profile only. Right
        // would be to say it for each.
        if self.validator.state.borrow().unreadable_paths.contains(&el.key()) {
            return None;
        }
        let parsed = self.parse(m, r, source, path);
        if parsed.is_none() {
            self.validator.state.borrow_mut().unreadable_paths.insert(el.key());
        }
        parsed
    }

    fn type_check(&self, r: &Release, e: &Expression, focus: &TypeDetails) -> std::result::Result<Checked, String> {
        let resource = Some(self.resource.as_str());
        self.validator.caught(r.engine.check_types(e, Some("Resource"), resource, focus.clone(), false, &self.host))
    }

    fn warn(&self, m: &mut Messages, r: &Release, checked: &Checked, path: &Rc<Path>) {
        for w in &checked.warnings {
            warning!(m, RULE, path, false, "VIEWDEFINITION_PATH_WARNING", &w.message, &r.note);
        }
    }

    fn check_where(&self, m: &mut Messages, r: &Release, el: &El, path: &Rc<Path>) -> bool {
        let Some(source) = el.text("path") else { return true };
        let Some(e) = self.parse_once(m, r, el, &source, path) else { return true };
        let resource = self.resource.as_str();
        let checked = r.engine.check_on(&e, Some("Resource"), Some(resource), &[Some(resource)], &self.host);
        match self.validator.caught(checked) {
            Err(e) => rule!(m, "exception", path, false, "VIEWDEFINITION_PATH_ERROR", e, &r.note),
            Ok(c) if !is_condition(&c.types) => {
                let id = "VIEWDEFINITION_PATH_WRONG_RETURN";
                rule!(m, RULE, path, false, id, source, c.types.describe(), &r.note)
            }
            Ok(c) => {
                self.warn(m, r, &c, path);
                true
            }
        }
    }

    fn check_select(
        &self,
        m: &mut Messages,
        r: &Release,
        el: &El,
        path: &Rc<Path>,
        focus: &TypeDetails,
        columns: &mut Vec<Option<Column>>,
    ) -> bool {
        let repeats = !el.children_named("repeat").is_empty();
        let (each, each_or_null) = (el.child("forEach"), el.child("forEachOrNull"));
        let several = [each.is_some(), each_or_null.is_some(), repeats].into_iter().filter(|b| *b).count() > 1;
        let mut ok = rule!(m, "invalid", path, !several, "VIEWDEFINITION_ITERATION_CONFLICT");
        let found = match each.or(each_or_null) {
            Some(e) => self.check_iteration(m, r, &e, &self.push(path, &e, None), focus),
            None if repeats => self.check_repeat(m, r, el, path, focus),
            None => Some(focus.clone()),
        };
        // Without types there is nothing to check the rest against.
        let Some(focus) = found else { return false };
        for (i, e) in el.children_named("column").iter().enumerate() {
            ok &= self.check_column(m, r, e, &self.push(path, e, Some(i)), &focus, columns);
        }
        for (i, e) in el.children_named("select").iter().enumerate() {
            ok &= self.check_select(m, r, e, &self.push(path, e, Some(i)), &focus, columns);
        }
        let branches = el.children_named("unionAll");
        if !branches.is_empty() {
            ok &= self.check_union(m, r, &branches, path, &focus, columns);
        }
        for i in 1..columns.len() {
            let (before, rest) = columns.split_at_mut(i);
            let Some(c) = &mut rest[0] else { continue };
            if !c.is_reported && before.iter().flatten().any(|b| b.name == c.name) {
                c.is_reported = true;
                rule!(m, RULE, path, false, "VIEWDEFINITION_DUPL_COL_NAME", &c.name);
            }
        }
        ok
    }

    fn check_iteration(&self, m: &mut Messages, r: &Release, el: &El, path: &Rc<Path>, focus: &TypeDetails) -> Option<TypeDetails> {
        let e = self.parse(m, r, &el.primitive_value()?, path)?;
        match self.type_check(r, &e, focus) {
            Err(e) => {
                rule!(m, "exception", path, false, "VIEWDEFINITION_PATH_ERROR", e, &r.note);
                None
            }
            Ok(c) => {
                self.warn(m, r, &c, path);
                Some(c.types.with_status(Status::Singleton))
            }
        }
    }

    /// The paths of `repeat` apply to what they yield themselves, so one that does not work on the
    /// starting type may still work on another.
    fn check_repeat(&self, m: &mut Messages, r: &Release, el: &El, path: &Rc<Path>, focus: &TypeDetails) -> Option<TypeDetails> {
        let mut types = TypeDetails::default();
        for (i, e) in el.children_named("repeat").iter().enumerate() {
            let Some(source) = e.primitive_value() else { continue };
            let path = self.push(path, e, Some(i));
            let Some(e) = self.parse(m, r, &source, &path) else { continue };
            match self.type_check(r, &e, focus) {
                Err(e) => {
                    warning!(m, RULE, &path, false, "VIEWDEFINITION_PATH_WARNING", e, &r.note);
                }
                Ok(c) => {
                    types.update(&c.types);
                    self.warn(m, r, &c, &path);
                }
            }
        }
        (!types.is_empty()).then(|| types.with_status(Status::Singleton))
    }

    /// The branches of a union have to make the same columns.
    fn check_union(
        &self,
        m: &mut Messages,
        r: &Release,
        branches: &[El],
        path: &Rc<Path>,
        focus: &TypeDetails,
        columns: &mut Vec<Option<Column>>,
    ) -> bool {
        let mut ok = true;
        let mut lists: Vec<Vec<Option<Column>>> = Vec::new();
        for (i, b) in branches.iter().enumerate() {
            let place = self.push(path, b, Some(i));
            if r.is_first {
                let mut own = Vec::new();
                ok &= self.check_select(m, r, b, &place, focus, &mut own);
                lists.push(own);
            } else {
                ok &= self.check_select(m, r, b, &place, focus, columns);
            }
        }
        warning!(m, RULE, path, branches.len() > 1, "VIEWDEFINITION_UNION_SINGLE");
        if r.is_first {
            let mut first = lists.remove(0);
            for (i, other) in lists.iter_mut().enumerate() {
                let i = i + 1;
                let difference = columns::difference(&mut first, other, true);
                let place = self.push(path, &branches[i], Some(i));
                ok &= rule!(m, "invalid", &place, difference.is_none(), "VIEWDEFINITION_UNION_MISMATCH", difference);
            }
            columns.append(&mut first);
        }
        ok
    }

    fn check_column(
        &self,
        m: &mut Messages,
        r: &Release,
        el: &El,
        path: &Rc<Path>,
        focus: &TypeDetails,
        columns: &mut Vec<Option<Column>>,
    ) -> bool {
        let Some(source) = el.text("path") else { return false };
        let Some(e) = self.parse_once(m, r, el, &source, path) else { return false };
        let checked = match self.type_check(r, &e, focus) {
            Ok(c) => c,
            Err(e) => return rule!(m, "exception", path, false, "VIEWDEFINITION_PATH_ERROR", e, &r.note),
        };
        self.warn(m, r, &checked, path);
        let types = &checked.types;
        let mut ok = true;
        let mut name = el.text("name");
        if name.is_none() {
            match e.distal_names(e.root).as_slice() {
                [Some(natural)] => {
                    let id = "VIEWDEFINITION_NAME_REQUIRED_HINT";
                    ok &= rule!(m, "invalid", path, is_valid_name(natural), id, *natural);
                    name = Some(natural.to_string());
                }
                _ => return rule!(m, "invalid", path, false, "VIEWDEFINITION_NAME_REQUIRED"),
            }
        }
        let name = name.unwrap_or_default();
        let is_collection = el.has_child("collection").then(|| el.text("collection").as_deref() == Some("true"));
        let is_single = types.status == Some(Status::Singleton);
        if is_collection == Some(true) {
            hint!(m, "informational", path, !is_single, "VIEWDEFINITION_COLLECTION_NOT_NEEDED", &source, &name);
            hint!(m, "informational", path, false, "VIEWDEFINITION_COLLECTION_NOT_ALWAYS");
        } else {
            hint!(m, "informational", path, is_single, "VIEWDEFINITION_COLLECTION_NEEDED1", &source, &name, &r.note);
        }
        let families = if matches!(&e[e.root].kind, Kind::Constant(Constant::Empty)) {
            vec!["null".to_string()]
        } else {
            let mut families = columns::families(types, columns::short_name);
            if let Some(stated) = el.text("type") {
                let own = family(&columns::short_name(&stated));
                if types.has_name(&stated) || families.contains(&own) {
                    families = vec![own];
                } else {
                    let id = "VIEWDEFINITION_TYPE_MISMATCH";
                    ok &= rule!(m, "invalid", path, false, id, &source, stated, types.describe(), &r.note);
                }
            }
            families
        };
        let [only] = families.as_slice() else {
            return rule!(m, "invalid", path, false, "VIEWDEFINITION_UNABLE_TO_TYPE", types.describe(), &r.note);
        };
        let simple = is_simple(only) || only == "null";
        if !hint!(m, "informational", path, simple, "VIEWDEFINITION_COMPLEX_TYPE", &source, only, &r.note) {
            return false;
        }
        if r.is_first {
            columns.push(Some(Column::new(name, is_collection, only.clone())));
        }
        ok
    }
}

/// Whether an expression gives one boolean.
fn is_condition(types: &TypeDetails) -> bool {
    types.is_singleton() && types.uris().len() == 1 && types.has_name("boolean")
}
