//! The entry point: settings, definitions and caches shared by many evaluations.

use super::check::Checker;
use super::error::{Error, Result};
use super::eval::{Limits, Log, Run};
use super::host::Host;
use super::item::Item;
use super::model::Model;
use super::node::Expression;
use super::parser;
use super::regex;
use super::text::hash_order;
use super::types::{Status, TypeDetails, FHIR_NS};
use crate::timezone::TimeZone;
use crate::context::{if_clear, Context};
use crate::definitions::StructureDefinition;
use crate::i18n::plural_id;
use crate::{msg, units};
use std::sync::Arc;
use std::time::Duration;

/// Settings with the names Java gives them.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Accepts strings in double quotes.
    pub allow_double_quotes: bool,
    /// Accepts functions that nothing defines, for expressions that are only parsed.
    pub allow_unknown_functions: bool,
    /// R2 and R3 invariants assume that `!=` works on empty sets.
    pub legacy_mode: bool,
    /// Lets `valueQuantity` find `value[x]` when it is a Quantity.
    pub allow_polymorphic_names: bool,
    /// Lets string functions work on other primitives.
    pub implicit_string_conversion: bool,
    /// Lets `as` be used on more than one item, which was not an error before R5.
    pub as_on_collections: bool,
    /// Matches FHIR type names in `is`, `as` and `ofType` whatever their case.
    pub types_ignore_case: bool,
    /// Offers every name at the start of an expression to the host first.
    pub host_constants_first: bool,
    /// Warns about choices that SQL on FHIR needs an `ofType()` for.
    pub sql_on_fhir_warnings: bool,
    /// Where the expression is, to add to error messages.
    pub location: Option<String>,
    /// How long an evaluation can take; zero for no limit.
    pub time_limit: Duration,
    /// The time zone of dates that have none. Java takes that of the machine it runs on.
    pub zone: TimeZone,
}

impl Settings {
    /// Java's defaults for a version of FHIR.
    pub fn for_version(version: &str) -> Settings {
        let old = ["1.0", "3.0"].iter().any(|v| version.starts_with(v));
        Settings {
            allow_double_quotes: false,
            allow_unknown_functions: false,
            legacy_mode: old,
            allow_polymorphic_names: false,
            implicit_string_conversion: false,
            as_on_collections: !is_r5_plus(version),
            types_ignore_case: false,
            host_constants_first: false,
            sql_on_fhir_warnings: false,
            location: None,
            time_limit: Duration::from_secs(60),
            zone: TimeZone::default(),
        }
    }
}

/// A warning from the type checker.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub id: &'static str,
    pub message: String,
}

/// What an expression can result in, and what is suspicious about it.
#[derive(Debug, Clone)]
pub struct Checked {
    pub types: TypeDetails,
    pub warnings: Vec<Warning>,
}

/// The result of an evaluation.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub items: Vec<Item>,
    /// What `trace()` recorded.
    pub log: Log,
}

/// What an expression is evaluated on.
#[derive(Clone, Default)]
pub struct Focus {
    /// `$this` and `%context`.
    pub item: Option<Item>,
    /// `%resource`
    pub resource: Option<Item>,
    /// `%rootResource`
    pub root: Option<Item>,
    /// Variables that are already defined, as if by `defineVariable()`.
    pub variables: Vec<(String, Vec<Item>)>,
}

impl Focus {
    /// An item in its resource, and the resource that contains that one if any.
    pub fn new(item: Item, resource: Item, root: Item) -> Focus {
        Focus { item: Some(item), resource: Some(resource), root: Some(root), variables: Vec::new() }
    }
}

pub struct Engine {
    pub model: Model,
    pub settings: Settings,
    pub(super) regexes: regex::Cache,
}

impl Engine {
    /// An engine with Java's settings for the context's version of FHIR.
    pub fn new(context: Arc<Context>) -> Engine {
        let settings = Settings::for_version(&context.version);
        Engine { model: Model::new(context), settings, regexes: regex::Cache::default() }
    }

    pub fn parse(&self, source: &str, host: &dyn Host) -> Result<Expression> {
        let host_function = |name: &str| host.function(name);
        let options = parser::Options {
            allow_double_quotes: self.settings.allow_double_quotes,
            allow_unknown_functions: self.settings.allow_unknown_functions,
            host_function: Some(&host_function),
        };
        parser::parse(source, options)
    }

    /// Evaluates against one item, which is also the resource if it is one.
    pub fn evaluate_on(&self, e: &Expression, item: Option<Item>, host: &dyn Host) -> Result<Outcome> {
        let resource = item.clone().filter(|i| i.is_resource(&self.model));
        let focus = Focus { root: resource.clone(), resource, item, variables: Vec::new() };
        self.evaluate(e, &focus, host)
    }

    pub fn evaluate(&self, e: &Expression, focus: &Focus, host: &dyn Host) -> Result<Outcome> {
        let limits = Limits::new(self.settings.time_limit);
        let done = if_clear(|| Run::new(self, e, focus, host, limits).run());
        done.map_err(|e| Error { message: units::written(&e.message).into_owned(), ..e })
    }

    /// Evaluates an invariant. If it does not hold, also gives the log, in the form it is added to messages.
    pub fn evaluate_to_bool(
        &self,
        e: &Expression,
        focus: &Focus,
        host: &dyn Host,
    ) -> Result<(bool, String)> {
        let outcome = self.evaluate(e, focus, host)?;
        let holds = self.to_bool(&outcome.items);
        let log = if holds || outcome.log.is_empty() { String::new() } else { format!(" ({})", units::written(&outcome.log.to_string())) };
        Ok((holds, log))
    }

    pub fn evaluate_to_string(&self, e: &Expression, focus: &Focus, host: &dyn Host) -> Result<String> {
        let items = self.evaluate(e, focus, host)?.items;
        super::eval::join(&items, &self.model).map(|t| units::written(&t).into_owned())
    }

    /// An item as text, as Java converts it to a string.
    pub fn text(&self, item: &Item) -> Result<String> {
        super::eval::join(std::slice::from_ref(item), &self.model).map(|t| units::written(&t).into_owned())
    }

    /// A compiled regular expression, kept for the next use.
    pub fn pattern(&self, source: &str) -> std::result::Result<Arc<regex::Pattern>, regex::Error> {
        self.regexes.get(source)
    }

    /// The boolean an invariant's result stands for.
    pub fn to_bool(&self, items: &[Item]) -> bool {
        match items {
            [only] if only.is_boolean(&self.model) => {
                only.text(&self.model).is_some_and(|t| t.eq_ignore_ascii_case("true"))
            }
            items => !items.is_empty(),
        }
    }

    /// Checks an expression used on a type, or on an element given by path. Without a context the
    /// host has to provide the first name.
    ///
    /// `root` and `resource` are the types of `%rootResource` and `%resource`.
    pub fn check(
        &self,
        e: &Expression,
        root: Option<&str>,
        resource: Option<&str>,
        context: Option<&str>,
        host: &dyn Host,
    ) -> Result<Checked> {
        let mut checker = Checker::new(self, e, host, root, resource);
        let types = if_clear(|| context.map(|c| checker.context_types(c, resource)).transpose())?;
        if_clear(|| checker.run(types, false))
    }

    /// Checks an expression used on an element of a structure, given by path.
    pub fn check_in(
        &self,
        e: &Expression,
        root: Option<&str>,
        structure: &Arc<StructureDefinition>,
        context: &str,
        host: &dyn Host,
    ) -> Result<Checked> {
        let mut checker = Checker::new(self, e, host, root, Some(&structure.url));
        let types = if_clear(|| checker.structure_types(structure, context))?;
        if_clear(|| checker.run(Some(types), false))
    }

    /// Checks an expression used on any of several types or element paths.
    pub fn check_on(
        &self,
        e: &Expression,
        root: Option<&str>,
        resource: Option<&str>,
        types: &[Option<&str>],
        host: &dyn Host,
    ) -> Result<Checked> {
        let mut checker = Checker::new(self, e, host, root, resource);
        let mut focus = TypeDetails::new(Status::Singleton, &[]);
        for t in types {
            let missing = "Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"t\" is null";
            if_clear(|| checker.add_type(t.ok_or_else(|| Error::new(missing))?, &mut focus))?;
        }
        if_clear(|| checker.run(Some(focus), false))
    }

    /// Checks an expression used on types that are already known. With `can_be_none`, names that
    /// none of the types have are not an error.
    pub fn check_types(
        &self,
        e: &Expression,
        root: Option<&str>,
        resource: Option<&str>,
        types: TypeDetails,
        can_be_none: bool,
        host: &dyn Host,
    ) -> Result<Checked> {
        if_clear(|| Checker::new(self, e, host, root, resource).run(Some(types), can_be_none))
    }

    /// The qualified name (`System.X`, `FHIR.x` or `CDA.x`) of a type in `is`, `as` or `ofType`.
    pub(super) fn resolve_type_name(&self, name: &str) -> Option<String> {
        const SYSTEM: [&str; 13] = [
            "Boolean", "String", "Integer", "Long", "Decimal", "Date", "DateTime", "Time",
            "Quantity", "SimpleTypeInfo", "ClassInfo", "ListTypeInfo", "TupleTypeInfo",
        ];
        match name.split_once('.') {
            None => match self.fhir_type_name(name) {
                Some(found) => Some(format!("FHIR.{found}")),
                None => SYSTEM.contains(&name).then(|| format!("System.{name}")),
            },
            Some(("System", n)) => SYSTEM.contains(&n).then(|| name.to_string()),
            Some(("FHIR", n)) => self.fhir_type_name(n).map(|found| format!("FHIR.{found}")),
            Some(("CDA", n)) => self.model.known_type(&cda_url(n)).map(|_| name.to_string()),
            Some(_) => None,
        }
    }

    fn fhir_type_name<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        if name.is_empty() || name.contains('.') {
            return None;
        }
        if self.model.known_type(name).is_some_and(|sd| sd.type_name == name) {
            return Some(name);
        }
        let found = self.settings.types_ignore_case.then(|| self.model.name_ignoring_case(name));
        found.flatten()
    }

    /// Adds the expression's location to a message, as Java does for messages about expressions.
    pub(super) fn locate(&self, message: String) -> String {
        match &self.settings.location {
            Some(location) => format!("{message} {}", msg!("FHIRPATH_LOCATION", location)),
            None => message,
        }
    }

    pub(super) fn error(&self, id: &'static str, message: String, e: &Expression, node: usize) -> Error {
        Error::at(id, self.locate(message), e[node].start)
    }

    /// As `error`. Java looks for a plural form of the location, which does not exist, and shows its
    /// id instead.
    pub(super) fn error_plural(
        &self,
        id: &'static str,
        count: usize,
        message: String,
        e: &Expression,
        node: usize,
    ) -> Error {
        let location = self.settings.location.as_ref();
        let suffix = location.map(|_| format!(" {}", plural_id(count, "FHIRPATH_LOCATION")));
        Error::at(id, message + &suffix.unwrap_or_default(), e[node].start)
    }

    /// Every data type and resource.
    pub(super) fn anything(&self, status: Status) -> TypeDetails {
        let mut names = hash_order(self.model.type_names().iter().map(String::as_str).collect());
        if self.model.has_nameless_type() {
            // Java makes an address of whatever the name is. A key that is null comes first in a map.
            names.insert(0, "null");
        }
        TypeDetails::new(status, &names)
    }
}

fn is_r5_plus(version: &str) -> bool {
    let major = version.split('.').next().and_then(|m| m.parse::<u32>().ok());
    major.is_some_and(|m| m >= 5) || version.starts_with("4.5")
}

pub(super) fn cda_url(name: &str) -> String {
    format!("http://hl7.org/cda/stds/core/StructureDefinition/{name}")
}

pub(super) fn fhir_url(name: &str) -> String {
    format!("{FHIR_NS}{name}")
}

/// Makes the error for a catalog message about a node of an expression.
macro_rules! fail {
    ($engine:expr, $e:expr, $node:expr, $id:literal $(, $arg:expr)*) => {
        $engine.error($id, $crate::msg!($id $(, $arg)*), $e, $node)
    };
}
pub(super) use fail;

/// As [`fail`], for a message with singular and plural forms.
macro_rules! fail_plural {
    ($engine:expr, $e:expr, $node:expr, $count:expr, $id:literal $(, $arg:expr)*) => {
        $engine.error_plural(
            $id,
            $count,
            $crate::i18n::format_plural($count, $id, &[$($crate::i18n::Arg::from($arg)),*]),
            $e,
            $node,
        )
    };
}
pub(super) use fail_plural;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fhirpath::NoHost;
    use crate::package::Package;

    /// An engine for R4 without any definitions, which literals do not need.
    fn engine() -> Engine {
        let manifest = br#"{"name":"hl7.fhir.r4.core","version":"4.0.1","fhirVersions":["4.0.1"]}"#;
        let packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(packed);
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        archive.append_data(&mut header, "package/package.json", &manifest[..]).unwrap();
        let data = archive.into_inner().unwrap().finish().unwrap();
        Engine::new(Arc::new(Context::new(Arc::new(Package::from_tgz(&data).unwrap()))))
    }

    fn evaluate(engine: &Engine, source: &str) -> String {
        let result = engine
            .parse(source, &NoHost)
            .and_then(|e| engine.evaluate_to_string(&e, &Focus::default(), &NoHost));
        result.unwrap_or_else(|e| format!("error: {e}"))
    }

    /// What is wrong with a pattern is a fault of its expression, and never something that ends the run.
    #[test]
    fn a_pattern_that_cannot_be_read_fails_its_expression_only() {
        let engine = engine();
        let patterns = ["(?-c)a", "(?x)\\uD83D \\uDE00", "[\\dx&&]", "\\x4\\Q1\\E", "(?c)[é]", "\\N{NOPE}", "\\X\\b{g}", "\\uDE00", "(", "[^", "\\"];
        for pattern in patterns {
            let written = pattern.replace('\\', "\\\\");
            for call in [format!("matches('{written}')"), format!("matchesFull('{written}')"), format!("replaceMatches('{written}', 'b')")] {
                let answer = evaluate(&engine, &format!("'aé😀'.{call}"));
                assert!(!answer.contains("Not implemented"), "{call}: {answer}");
            }
        }
    }

    #[test]
    fn evaluates_literals_as_java_does() {
        let engine = engine();
        for (source, expected) in [
            ("1.10 + 2.2", "3.30"),
            ("7 div 2 | 7 mod 2 | 3", "3,1"),
            ("1 'g' = 1000 'mg'", "true"),
            ("(1 | 2 | 3).where($this > 1).select($this * 2)", "4,6"),
            ("(1 | 2 | 3).aggregate($this + $total, 0)", "6"),
            ("'a,b'.split(',').join('-')", "a-b"),
            ("'abc'.replaceMatches('(b)', '<$1>')", "a<b>c"),
            ("@2020-01-31 + 1 month", "2020-02-29"),
            ("@2020-01 = @2020-01-01", ""),
            ("{}.exists() or true", "true"),
            ("(1).defineVariable('x', 5).select(%x + 1)", "6"),
            ("'<p>a <b>b</b></p>'.htmlChecks()", "true"),
            ("'<p><script>x</script></p>'.htmlChecks()", "false"),
            ("'<p>not closed'.htmlChecks()", "false"),
        ] {
            assert_eq!(evaluate(&engine, source), expected, "{source}");
        }
    }

    #[test]
    fn total_belongs_to_the_aggregate_around_it() {
        let engine = engine();
        for (source, expected) in [
            ("(1 | 2 | 3).aggregate($total.combine($this), {}).count()", "3"),
            ("(1 | 2 | 3).aggregate($total.combine($total), 7).count()", "8"),
            ("(1 | 2 | 3).aggregate(iif($total > $this, $total, $this), 0)", "3"),
            // The inner one has its own, and the outer one is as it was afterwards.
            ("(1 | 2).aggregate($total + (10 | 20).aggregate($total + $this, 0), 100)", "160"),
            ("(1 | 2).aggregate((10 | 20).aggregate($total + $this, 0) + $total, 100)", "160"),
            // For its first value there is none.
            ("(1 | 2).aggregate((10 | 20).aggregate($total + $this, $total), 100)", ""),
            ("(1 | 2).aggregate($total.combine((3 | 4).aggregate($total.combine($this), $total)), 0).count()", "5"),
        ] {
            assert_eq!(evaluate(&engine, source), expected, "{source}");
        }
    }

    #[test]
    fn combine_is_refused_at_the_limit_and_not_before() {
        let engine = engine();
        // With a limit of ten items.
        let evaluate = |source: &str| {
            let e = engine.parse(source, &NoHost).unwrap();
            let mut limits = Limits::new(Default::default());
            limits.items = 10;
            let result = Run::new(&engine, &e, &Focus::default(), &NoHost, limits).run();
            result.map_or_else(|e| e.to_string(), |o| o.items.len().to_string())
        };
        let of = |n: usize| format!("'{}'.split(',')", vec!["x"; n].join(","));
        let is_refusal = |text: &str| text.contains("10") && text.parse::<usize>().is_err();
        for (left, right) in [(4, 5), (5, 5), (5, 6), (1, 10), (10, 1), (9, 1)] {
            let all = left + right;
            let found = evaluate(&format!("{}.combine({})", of(left), of(right)));
            assert!(if all > 10 { is_refusal(&found) } else { found == all.to_string() }, "{left} and {right}: {found}");
            // Also if nobody looks at the result.
            let unused = evaluate(&format!("iif({}.combine({}).exists(), 1, 2)", of(left), of(right)));
            assert!(if all > 10 { is_refusal(&unused) } else { unused == "1" }, "{left} and {right}, unused: {unused}");
        }
        // Doubled in each step: 2, 4, 8, and then 16.
        assert_eq!(evaluate("(1 | 2 | 3).aggregate($total.combine($total), 7)"), "8");
        assert!(is_refusal(&evaluate("(1 | 2 | 3 | 4).aggregate($total.combine($total), 7)")));
        // An error in the parameter comes first, as that is evaluated first.
        let error = evaluate(&format!("{}.combine((1 | 2).single())", of(10)));
        assert!(!is_refusal(&error), "{error}");
    }

    #[test]
    fn stops_an_expensive_pattern() {
        let source = format!("'{}'.matches('(a|aa)*(a|aa)*(a|aa)*c\\\\1')", "a".repeat(5000));
        // After so many steps, however long a busy machine takes for them.
        let result = evaluate(&engine(), &source);
        assert!(result.starts_with("error: Timeout evaluating regex: "), "{result}");
    }
}
