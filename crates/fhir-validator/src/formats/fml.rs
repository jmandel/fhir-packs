//! The FHIR mapping language: a StructureMap as text, as in Java's `FmlParser`.
//!
//! Java builds the elements with functions that look for a place in the definitions, and leaves out
//! positions here and there. Both can be seen in messages, so this follows it step by step.

use super::{Fragment, Options, Parsed, NO_PATH};
use crate::context::Context;
use crate::definitions::ext;
use crate::element::{Element, Format, Id, Property, Special, Tree};
use crate::fhirpath::error::{Error, Location};
use crate::fhirpath::lexer::Lexer;
use crate::fhirpath::parser::{parse_from, Options as PathOptions};
use crate::fhirpath::text::{capitalize, escape_fhirpath, is_decimal, is_integer, uncapitalize};
use crate::message::{Severity, ValidationMessage};
use crate::signatures::null_call;
use std::collections::HashMap;
use std::sync::Arc;

/// The variable of rules that do not name one.
pub(super) const AUTO_VARIABLE: &str = "vvv";
pub(super) const REFERENCES_CONTAINED: &str = "http://hl7.org/fhir/StructureDefinition/referencesContained";

/// How deep rules nest, as in the other formats.
const MAX_DEPTH: usize = 500;

/// Why reading stopped.
pub(super) enum Stop {
    /// A problem in the text, with its place.
    Syntax(String, Location),
    /// An exception that Java reports without a place.
    Exception(String),
    /// Java fails altogether.
    Fatal(String),
}

pub(super) type Result<T> = std::result::Result<T, Stop>;

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        match e.location {
            Some(at) => Stop::Syntax(e.message, at),
            None => Stop::Exception(e.message),
        }
    }
}

pub fn parse(context: &Context, source: &str, options: &Options) -> super::Result<Parsed> {
    let lexer = Lexer::for_map(source).map_err(|e| e.message)?;
    if lexer.done() {
        return Err(lexer.error("Map Input cannot be empty").message);
    }
    // `map-of-r6-without-its-model` in docs/JAVA-BUGS.md: R6 has StructureMap in a guide of its own, hl7.fhir.uv.mapping-language, and
    // without it the definition is null, which ends Java's validation.
    let Some(sd) = context.fetch_type("StructureMap") else {
        // Own text: Java ends here.
        let text = "The map is not checked, since the definition of StructureMap is not loaded. In R6 it is in the guide \
                    hl7.fhir.uv.mapping-language";
        if options.unchecked {
            return Err(text.into());
        }
        let mut fragment = Fragment::focus("fml", source.as_bytes());
        fragment.messages.push(ValidationMessage::new(Severity::Fatal, "not-found", (0, 0), Some("StructureMap".into()), text.into()));
        return Ok(Parsed::one(fragment));
    };
    let property = Property::root(sd.clone()).ok_or("Index 0 out of bounds for length 0")?;
    let mut root = Element::new(property.name(), property.clone()).at(0, 0, &*sd.type_name);
    if crate::tree::is_flagged(&sd.source, ext::ADDITIONAL_RESOURCE) {
        root.rare.resource_definition = Some(sd.versioned_url());
    }
    let mut tree = Tree { format: Format::Fml, ..Tree::default() };
    tree.add(None, root);
    let value_id = if context.version.starts_with('5') || context.version.starts_with('6') { "valueId" } else { "value" };
    let mut parser = Parser { context, lexer, tree, value_id, runs: HashMap::new(), left_out: Vec::new() };
    let mut fragment = Fragment::focus("fml", source.as_bytes());
    let result = parser.map();
    fragment.messages.append(&mut parser.left_out);
    let (at, path, text) = match result {
        Ok(()) => ((0, 0), "", None),
        Err(Stop::Fatal(e)) => return Err(e),
        Err(Stop::Syntax(e, at)) => ((at.line as i32, at.column as i32), "??", Some(e)),
        Err(Stop::Exception(e)) => ((-1, -1), "?", Some(e)),
    };
    if let Some(text) = text {
        if options.unchecked {
            return Err(text);
        }
        let message = ValidationMessage::new(Severity::Fatal, "invalid", at, Some(path.into()), text);
        fragment.messages.push(message);
    }
    fragment.tree = Some(parser.tree);
    Ok(Parsed::one(fragment))
}

/// What a concept map in the text has so far.
#[derive(Default)]
struct Mappings {
    prefixes: HashMap<Option<String>, String>,
    /// For the address of each source its first group, and that for each target.
    groups: HashMap<String, (Id, HashMap<Option<String>, Id>)>,
}

struct Parser<'a> {
    context: &'a Context,
    lexer: Lexer,
    tree: Tree,
    /// Where the name of a variable goes in a parameter.
    value_id: &'static str,
    /// The names of the children of each element in their order, and how many follow one another with the same. A map can have
    /// any number of children, but only few names, so what is asked for each child is asked of these.
    runs: HashMap<Id, Vec<(String, usize)>>,
    /// What the version of FHIR has no element for.
    left_out: Vec<ValidationMessage>,
}

/// Whether an element with this name can be a use of a property.
fn matches(name: &str, property: &str) -> bool {
    match property.strip_suffix("[x]") {
        Some(base) => name.starts_with(base),
        None => name == property,
    }
}

/// The characters of a text that an id can have.
pub(super) fn make_id(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')).collect()
}

// Building the tree.
impl Parser<'_> {
    fn properties(&self, id: Id) -> Result<Arc<crate::element::Properties>> {
        let element = &self.tree[id];
        element.property.children(self.context, &element.name, None).map_err(Stop::Exception)
    }

    fn insert(&mut self, parent: Id, at: usize, element: Element) -> Id {
        crate::budget::look_for_table::<(Id, Vec<(String, usize)>)>(self.runs.len(), self.runs.capacity());
        let runs = self.runs.entry(parent).or_default();
        let (mut run, mut rest) = (0, at);
        while runs.get(run).is_some_and(|r| r.1 < rest) {
            rest -= runs[run].1;
            run += 1;
        }
        // Here it is in a run, or between one and the next.
        if let Some(own) = (run..runs.len().min(run + 2)).find(|i| runs[*i].0 == element.name && (*i == run || runs[run].1 == rest)) {
            runs[own].1 += 1;
        } else if rest == 0 {
            runs.insert(run, (element.name.clone(), 1));
        } else {
            let after = runs[run].1 - rest;
            runs[run].1 = rest;
            if after > 0 {
                let name = runs[run].0.clone();
                runs.insert(run + 1, (name, after));
            }
            runs.insert(run + 1, (element.name.clone(), 1));
        }
        let id = self.tree.add(Some(parent), element);
        let children = &mut self.tree[parent].children;
        if at + 1 < children.len() {
            children.pop();
            children.insert(at, id);
        }
        id
    }

    fn runs(&self, parent: Id) -> &[(String, usize)] {
        self.runs.get(&parent).map_or(&[], Vec::as_slice)
    }

    /// The definition of a child, if this version of FHIR has one.
    fn property(&self, id: Id, name: &str) -> Result<Option<Arc<Property>>> {
        Ok(self.properties(id)?.iter().find(|p| p.name() == name).cloned())
    }

    /// Says at this place that a part of the text is not in the resource. In Java such a part ends everything, since
    /// the elements are made without asking if the definition has them: `maps-with-parts-of-later-versions` in docs/JAVA-BUGS.md.
    fn leave_out(&mut self, text: String) {
        let at = self.lexer.location();
        let at = (at.line as i32, at.column as i32);
        self.left_out.push(ValidationMessage::new(Severity::Error, "not-supported", at, Some("??".into()), text));
    }

    fn unknown<T>(&self, name: &str, parent: Id, what: &str) -> Result<T> {
        Err(Stop::Fatal(format!("Unrecognised {what} on {}", self.tree[parent].name).replace("{}", name)))
    }

    /// Adds a child after those that come before it by definition.
    fn add(&mut self, parent: Id, name: &str) -> Result<Id> {
        let (mut at, mut run) = (0, 0);
        for property in self.properties(parent)?.iter() {
            while let Some((_, count)) = self.runs(parent).get(run).filter(|r| matches(&r.0, property.name())) {
                at += count;
                run += 1;
            }
            if property.name() == name {
                if !property.is_list() && self.has(parent, name) {
                    let on = &self.tree[parent].name;
                    return Err(Stop::Fatal(format!("{name} on {on} is not a list, so can't add an element")));
                }
                return Ok(self.insert(parent, at, Element::new(name, property.clone()).at(0, 0, NO_PATH)));
            }
        }
        self.unknown(name, parent, "property '{}'")
    }

    fn add_here(&mut self, parent: Id, name: &str) -> Result<Id> {
        let id = self.add(parent, name)?;
        self.mark(id, self.lexer.location());
        Ok(id)
    }

    /// Gives the child, if it is there and cannot repeat, or adds one.
    fn make(&mut self, parent: Id, name: &str) -> Result<Id> {
        if let Some(found) = self.child(parent, name) {
            let old = &self.tree[found];
            if !old.is_in_list() {
                return Ok(found);
            }
            let mut element = Element::new(name, old.property.clone()).at(0, 0, NO_PATH);
            element.type_name = old.type_name.clone();
            (element.holder, element.special) = (old.holder.clone(), old.special);
            return Ok(self.append(parent, element));
        }
        for property in self.properties(parent)?.iter() {
            if property.name() == name {
                return Ok(self.append(parent, Element::new(name, property.clone()).at(0, 0, NO_PATH)));
            }
            let base = property.name().strip_suffix("[x]");
            let Some(type_name) = base.and_then(|b| name.strip_prefix(b)) else { continue };
            let lower = uncapitalize(type_name);
            let type_name = if self.context.is_primitive(&lower) { lower } else { type_name.to_string() };
            let mut element = Element::new(name, property.clone()).at(0, 0, NO_PATH);
            element.type_name = Some(type_name);
            element.index = self.next_index(parent, name);
            let mut at = 0;
            for p in self.properties(parent)?.iter() {
                let runs = self.runs(parent);
                let last = runs.iter().rposition(|r| r.0 == p.name());
                at = at.max(last.map_or(0, |i| runs[..=i].iter().map(|r| r.1).sum()));
                if Arc::ptr_eq(p, property) {
                    break;
                }
            }
            return Ok(self.insert(parent, at, element));
        }
        self.unknown(name, parent, "name {}")
    }

    /// Java numbers elements that do not repeat here too, unlike in the other formats.
    fn next_index(&self, parent: Id, name: &str) -> Option<usize> {
        Some(self.runs(parent).iter().filter(|r| r.0 == name).map(|r| r.1).sum())
    }

    fn append(&mut self, parent: Id, mut element: Element) -> Id {
        element.index = self.next_index(parent, &element.name);
        self.insert(parent, self.tree[parent].children.len(), element)
    }

    fn mark(&mut self, id: Id, at: Location) {
        let element = &mut self.tree[id];
        (element.line, element.col) = (at.line as i32, at.column as i32);
    }

    /// Makes a child without a position.
    fn set(&mut self, parent: Id, name: &str, value: impl Into<Option<String>>) -> Result<Id> {
        let id = self.make(parent, name)?;
        self.tree[id].value = value.into();
        Ok(id)
    }

    /// Makes a child whose value comes from the text. As in Java, it is marked with where the lexer
    /// is before the value is read, which is the end of the current token.
    fn read(
        &mut self,
        parent: Id,
        name: &str,
        value: impl FnOnce(&mut Self) -> Result<Option<String>>,
    ) -> Result<()> {
        let id = self.make(parent, name)?;
        self.mark(id, self.lexer.location());
        self.tree[id].value = value(self)?;
        Ok(())
    }

    fn set_here(&mut self, parent: Id, name: &str, value: &str) -> Result<()> {
        self.read(parent, name, |_| Ok(Some(value.into())))
    }

    fn all(&self, parent: Id, name: &str) -> Vec<Id> {
        let (children, mut at) = (&self.tree[parent].children, 0);
        let mut found = Vec::new();
        for (own, count) in self.runs(parent) {
            if own == name {
                found.extend(&children[at..at + count]);
            }
            at += count;
        }
        found
    }

    /// The first child with this name.
    fn child(&self, parent: Id, name: &str) -> Option<Id> {
        let run = self.runs(parent).iter().position(|r| r.0 == name)?;
        let before: usize = self.runs(parent)[..run].iter().map(|r| r.1).sum();
        Some(self.tree[parent].children[before])
    }

    fn has(&self, parent: Id, name: &str) -> bool {
        self.runs(parent).iter().any(|r| r.0 == name)
    }

    fn value(&self, parent: Id, name: &str) -> Option<&str> {
        self.tree[self.child(parent, name)?].value.as_deref()
    }
}

/// Reading tokens, for this parser and the one in `map_loader.rs`.
pub(super) trait Tokens {
    fn lexer(&self) -> &Lexer;
    fn lexer_mut(&mut self) -> &mut Lexer;
    /// Java's name for the class of the lexer.
    fn lexer_class(&self) -> &'static str;

    fn has_token(&self, token: &str) -> bool {
        self.lexer().is(token)
    }

    /// Before a rule is read, which reads those in it.
    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            // Own text: Java has no limit, and its stack is full.
            return Err(self.lexer().error(&format!("Rules are nested more than {MAX_DEPTH} levels deep")).into());
        }
        Ok(())
    }

    fn token(&mut self, token: &str) -> Result<()> {
        if !self.lexer().is(token) {
            let text = format!("Found \"{}\" expecting \"{token}\"", self.lexer().shown());
            return Err(self.lexer().error(&text).into());
        }
        Ok(self.lexer_mut().next()?)
    }

    fn take_if(&mut self, token: &str) -> Result<bool> {
        let found = self.lexer().is(token);
        if found {
            self.lexer_mut().next()?;
        }
        Ok(found)
    }

    fn take(&mut self) -> Result<Option<String>> {
        let at_end = self.lexer().at_end();
        let token = self.lexer_mut().take()?;
        Ok((!at_end).then_some(token))
    }

    fn take_dotted(&mut self) -> Result<Option<String>> {
        let null = |t: Option<String>| t.unwrap_or("null".into());
        let mut text = null(self.take()?);
        while self.has_token(".") {
            text += &null(self.take()?);
            text += &null(self.take()?);
        }
        Ok(Some(text))
    }

    /// Fails as Java does when it uses the current token at the end of the text.
    fn need_token(&self, method: &str) -> Result<()> {
        if !self.lexer().at_end() {
            return Ok(());
        }
        let of = format!("the return value of \"{}.getCurrent()\"", self.lexer_class());
        Err(Stop::Exception(null_call(method, &of)))
    }

    fn skip_token(&mut self, token: &str) -> Result<()> {
        self.need_token("String.equals(Object)")?;
        self.take_if(token).map(drop)
    }

    fn is_string(&self) -> Result<bool> {
        if self.lexer().at_end() {
            return Err(Stop::Exception(null_call("String.charAt(int)", "\"string\"")));
        }
        Ok(self.lexer().is_string())
    }

    fn constant(&mut self, what: &str) -> Result<Option<String>> {
        self.is_string()?;
        Ok(Some(self.lexer_mut().take_string(what)?))
    }

    /// A name, without quotes if it has any.
    fn name(&mut self) -> Result<Option<String>> {
        match self.take()? {
            None => Err(Stop::Exception(null_call("String.startsWith(String)", "\"s\""))),
            Some(t) if t.starts_with(['"', '`']) => Ok(Some(self.lexer().unquote(&t)?)),
            t => Ok(t),
        }
    }

    fn code(&mut self) -> Result<Option<String>> {
        self.need_token("String.startsWith(String)")?;
        if self.lexer().current().starts_with('"') { self.constant("code") } else { self.take() }
    }

    fn all_comments(&mut self) -> Option<String> {
        let comments = std::mem::take(&mut self.lexer_mut().comments);
        let comments: Vec<String> = comments.into_iter().filter(|c| !c.is_empty()).collect();
        (!comments.is_empty()).then(|| comments.join("\r\n"))
    }

    fn first_comment(&mut self) -> Option<String> {
        (!self.lexer().comments.is_empty()).then(|| self.lexer_mut().comments.remove(0))
    }

    /// Takes a token, and a comment after it on the same line. The comment is lost.
    fn token_with_comment(&mut self, token: &str) -> Result<()> {
        let line = self.lexer().location().line;
        self.token(token)?;
        if self.lexer().comment_location.is_some_and(|at| at.line == line) {
            self.first_comment();
        }
        Ok(())
    }

    fn expression(&mut self, keep_brackets: bool) -> Result<Option<String>> {
        let e = parse_from(self.lexer_mut(), PathOptions::default())?;
        Ok(Some(if keep_brackets { e } else { e.without_outer_group() }.to_string()))
    }
}

impl Tokens for Parser<'_> {
    fn lexer(&self) -> &Lexer {
        &self.lexer
    }

    fn lexer_mut(&mut self) -> &mut Lexer {
        &mut self.lexer
    }

    fn lexer_class(&self) -> &'static str {
        "org.hl7.fhir.services.fhirpath.FHIRLexer"
    }
}

// The language.
impl Parser<'_> {
    fn map(&mut self) -> Result<()> {
        let map = 0;
        if self.take_if("map")? {
            self.read(map, "url", |p| p.constant("url"))?;
            self.token("=")?;
            self.read(map, "name", |p| p.constant("name"))?;
            if !self.lexer.comments.is_empty() {
                self.read(map, "description", |p| Ok(Some(p.all_comments().unwrap_or_default())))?;
            }
        }
        while self.take_if("///")? {
            let field = self.take_dotted()?.unwrap_or_default();
            self.token("=")?;
            match field.as_str() {
                "url" | "name" | "title" | "version" | "status" => {
                    self.read(map, &field, |p| p.constant(&field))?;
                }
                "description" => self.read(map, "description", |p| {
                    p.is_string()?;
                    Ok(Some(p.lexer.take_markdown("description")?))
                })?,
                "experimental" if self.is_string()? => self.read(map, "experimental", |p| {
                    let value = p.constant("experimental")?;
                    Ok(Some((value.as_deref() == Some("true")).to_string()))
                })?,
                "experimental" => {
                    let value = if self.has_token("true") { "true" } else { "false" };
                    self.token(value)?;
                    self.set_here(map, "experimental", value)?;
                }
                _ => drop(self.constant("nothing")?),
            }
        }
        self.lexer.metadata = false;
        if !self.has(map, "status") {
            self.set(map, "status", "draft".to_string())?;
        }
        if !self.has(map, "id") {
            let id = self.value(map, "name").map(make_id);
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                self.set(map, "id", id)?;
            }
        }
        if !self.has(map, "description") && self.has(map, "title") {
            let title = self.value(map, "title").map(str::to_string);
            self.set(map, "description", title)?;
        }
        while self.has_token("conceptmap") {
            self.concept_map(map)?;
        }
        while self.has_token("uses") {
            self.uses(map)?;
        }
        while self.take_if("imports")? {
            let import = self.add_here(map, "import")?;
            self.tree[import].value = self.constant("url")?;
            self.skip_token(";")?;
        }
        while self.has_token("conceptmap") {
            self.concept_map(map)?;
        }
        while self.take_if("let")? {
            if self.property(map, "const")?.is_none() {
                // Own text: Java ends here.
                self.leave_out(format!("StructureMap has no constants in FHIR {}, so this one is left out", self.context.version));
                self.take()?;
                self.token("=")?;
                self.expression(false)?;
                self.skip_token(";")?;
                continue;
            }
            let constant = self.add_here(map, "const")?;
            self.read(constant, "name", |p| p.take())?;
            self.token("=")?;
            self.read_expression(constant, "value")?;
            self.skip_token(";")?;
        }
        while !self.lexer.done() {
            self.group(map)?;
        }
        Ok(())
    }

    /// Makes a child for an expression. Java marks these with the end of the expression, since the
    /// place it keeps moves on with the lexer.
    fn read_expression(&mut self, parent: Id, name: &str) -> Result<()> {
        let text = self.expression(false)?;
        self.read(parent, name, |_| Ok(text))
    }

    fn concept_map(&mut self, map: Id) -> Result<()> {
        self.token("conceptmap")?;
        let concept_map = self.make(map, "contained")?;
        // Java reports a second definition of the type as it does any other fault in the text.
        self.context.type_raw("ConceptMap").map_err(Stop::Exception)?;
        // Own text: every release has it.
        let sd = self.context.fetch_type("ConceptMap").ok_or(Stop::Fatal("ConceptMap is not defined".into()))?;
        let root = Property::root(sd).ok_or(Stop::Fatal("Index 0 out of bounds for length 0".into()))?;
        let element = &mut self.tree[concept_map];
        element.special = Special::from_property(element.holder.as_ref().unwrap_or(&element.property));
        element.holder = Some(element.property.clone());
        element.property = Arc::new(root);
        element.type_name = Some("ConceptMap".into());
        let id = self.make(concept_map, "id")?;
        self.mark(id, self.lexer.location());
        let value = self.constant("map id")?;
        if value.as_ref().is_some_and(|v| v.starts_with('#')) {
            return Err(self.lexer.error("Concept Map identifier must not start with #").into());
        }
        self.tree[id].value = value;
        let status = self.value(map, "status").map(str::to_string);
        self.set(concept_map, "status", status)?;
        self.token("{")?;
        let mut known = Mappings::default();
        while self.take_if("prefix")? {
            let name = self.take()?;
            self.token("=")?;
            known.prefixes.insert(name, self.constant("prefix url")?.unwrap_or_default());
        }
        while self.take_if("unmapped")? {
            self.token("for")?;
            let source = self.prefix(&known)?;
            let group = self.concept_group(concept_map, &mut known, source, None)?;
            self.token("=")?;
            let mode = self.take()?.ok_or_else(|| Stop::Exception(null_call("String.equals(Object)", "\"v\"")))?;
            if mode != "provided" {
                return Err(self.lexer.error("Only unmapped mode PROVIDED is supported at this time").into());
            }
            let unmapped = self.make(group, "unmapped")?;
            self.set_here(unmapped, "mode", "use-source-code")?;
        }
        while !self.has_token("}") {
            self.mapping(concept_map, &mut known)?;
        }
        self.token("}")
    }

    fn mapping(&mut self, concept_map: Id, known: &mut Mappings) -> Result<()> {
        let has_comments = !self.lexer.comments.is_empty();
        let comments = self.all_comments().unwrap_or_default();
        let source = self.prefix(known)?;
        self.token(":")?;
        let code = self.code()?;
        // The relationship, and what it is called before R5.
        let (relationship, equivalence) = match self.take()?.as_deref() {
            None => return Err(Stop::Exception(null_call("String.equals(Object)", "\"token\""))),
            Some("-") => ("related-to", "relatedto"),
            Some("=") => ("related-to", "equal"),
            Some("==") => ("equivalent", "equivalent"),
            Some("!=") => ("not-related-to", "disjoint"),
            Some("<=") => ("source-is-narrower-than-target", "wider"),
            Some(">=") => ("source-is-broader-than-target", "narrower"),
            Some(other) => {
                return Err(self.lexer.error(&format!("Unknown relationship token '{other}'")).into());
            }
        };
        let target = self.prefix(known)?;
        let group = self.concept_group(concept_map, known, source, Some(target))?;
        let element = self.add(group, "element")?;
        if has_comments {
            self.tree[element].rare.comments = comments.split("\r\n").map(str::to_string).collect();
        }
        let code = match code {
            Some(c) if c.starts_with('"') => Some(self.lexer.unquote(&c)?),
            c => c,
        };
        self.read(element, "code", |_| Ok(code))?;
        let target = self.add(element, "target")?;
        // `maps-with-parts-of-later-versions` in docs/JAVA-BUGS.md: Java always writes `relationship`, and ends where there is none.
        let is_old = self.property(target, "relationship")?.is_none() && self.property(target, "equivalence")?.is_some();
        let (name, value) = if is_old { ("equivalence", equivalence) } else { ("relationship", relationship) };
        self.set_here(target, name, value)?;
        self.token(":")?;
        self.read(target, "code", |p| p.code())?;
        if let Some(at) = self.lexer.comment_location.filter(|_| !self.lexer.comments.is_empty()) {
            let comment = self.first_comment();
            let id = self.set(target, "comment", comment)?;
            self.mark(id, at);
        }
        Ok(())
    }

    /// Finds the group for a source and a target, or makes it. Without a target it is the first of the source.
    fn concept_group(&mut self, map: Id, known: &mut Mappings, source: String, target: Option<String>) -> Result<Id> {
        if let Some((first, by_target)) = known.groups.get(&source) {
            if let Some(found) = target.is_none().then_some(first).or(by_target.get(&target)) {
                return Ok(*found);
            }
        }
        let group = self.add(map, "group")?;
        self.set(group, "source", source.clone())?;
        self.set(group, "target", target.clone())?;
        known.groups.entry(source).or_insert_with(|| (group, HashMap::new())).1.insert(target, group);
        Ok(group)
    }

    fn prefix(&mut self, known: &Mappings) -> Result<String> {
        let name = self.take()?;
        match known.prefixes.get(&name) {
            Some(url) => Ok(url.clone()),
            None => {
                let name = name.unwrap_or("null".into());
                Err(self.lexer.error(&format!("Unknown prefix '{name}'")).into())
            }
        }
    }

    fn uses(&mut self, map: Id) -> Result<()> {
        let comment = self.all_comments();
        self.token("uses")?;
        let structure = self.add(map, "structure")?;
        self.read(structure, "url", |p| p.constant("url"))?;
        if comment.is_some() {
            self.set(structure, "documentation", comment)?;
        }
        if self.take_if("alias")? {
            self.read(structure, "alias", |p| p.take())?;
        }
        self.token("as")?;
        if self.lexer.at_end() {
            return Err(Stop::Exception(null_call("String.equals(Object)", "\"kw\"")));
        }
        let mode = self.lexer.current().to_string();
        self.token_with_comment(&mode)?;
        self.set_here(structure, "mode", &mode)
    }

    fn group(&mut self, map: Id) -> Result<()> {
        let comment_at = self.lexer.comment_location;
        let comment = self.all_comments();
        self.token("group")?;
        let group = self.add_here(map, "group")?;
        if let (Some(_), Some(at)) = (&comment, comment_at) {
            let id = self.set(group, "documentation", comment)?;
            self.mark(id, at);
        }
        if self.take_if("for")? {
            let mode = if self.take_if("type")? {
                self.token("+")?;
                "type-and-types"
            } else {
                "types"
            };
            self.token("types")?;
            self.set_here(group, "typeMode", mode)?;
        }
        // JAVA-BUG(every-map-of-r4): before R5 there has to be a mode, `none` if the text has none, and a `contextType` with
        // each context of a target. They are not made here.
        self.read(group, "name", |p| p.take())?;
        let is_new = self.take_if("(")?;
        if is_new {
            while !self.has_token(")") {
                if self.lexer.done() {
                    // Java goes on for ever.
                    break;
                }
                self.input(group, true)?;
                self.take_if(",")?;
            }
            self.take()?;
        }
        if self.take_if("extends")? {
            self.read(group, "extends", |p| p.take())?;
        }
        if is_new {
            if self.take_if("<")? {
                self.token("<")?;
                if self.has_token("types") {
                    self.set_here(group, "typeMode", "types")?;
                    self.token("types")?;
                } else {
                    self.set_here(group, "typeMode", "type-and-types")?;
                    self.token("type")?;
                    self.token("+")?;
                }
                self.token(">")?;
                self.token(">")?;
            }
            self.token("{")?;
        } else {
            while self.has_token("input") {
                self.input(group, false)?;
            }
        }
        while !self.has_token(if is_new { "}" } else { "endgroup" }) {
            if self.lexer.done() {
                return Err(self.lexer.error("premature termination expecting 'endgroup'").into());
            }
            self.rule(group, is_new, 1)?;
        }
        self.lexer.next()?;
        if is_new {
            self.take_if(";")?;
        }
        Ok(())
    }

    fn input(&mut self, group: Id, is_new: bool) -> Result<()> {
        let input = self.add_here(group, "input")?;
        if is_new {
            self.read(input, "mode", |p| p.take())?;
        } else {
            self.token("input")?;
        }
        self.read(input, "name", |p| p.take())?;
        if self.take_if(":")? {
            self.read(input, "type", |p| p.take())?;
        }
        if !is_new {
            self.token("as")?;
            self.read(input, "mode", |p| p.take())?;
            if let Some(at) = self.lexer.comment_location.filter(|_| !self.lexer.comments.is_empty()) {
                let comment = self.first_comment();
                let id = self.set(input, "documentation", comment)?;
                self.mark(id, at);
            }
            self.skip_token(";")?;
        }
        Ok(())
    }

    fn rule(&mut self, parent: Id, is_new: bool, depth: usize) -> Result<()> {
        self.check_depth(depth)?;
        let rule = self.add_here(parent, "rule")?;
        if !is_new {
            self.read(rule, "name", |p| p.take_dotted())?;
            self.token(":")?;
            self.token("for")?;
        } else if let Some(at) = self.lexer.comment_location.filter(|_| !self.lexer.comments.is_empty()) {
            let comment = self.all_comments().unwrap_or_default();
            let id = self.set(rule, "documentation", comment)?;
            self.mark(id, at);
        }
        self.source(rule)?;
        while self.take_if(",")? {
            self.source(rule)?;
        }
        if self.take_if(if is_new { "->" } else { "make" })? {
            self.target(rule)?;
            while self.take_if(",")? {
                self.target(rule)?;
            }
        }
        if is_new && self.has_token(":") {
            return self.identity_rules(parent, rule);
        }
        if self.take_if("then")? {
            if self.take_if("{")? {
                while !self.has_token("}") {
                    if self.lexer.done() {
                        let text = "premature termination expecting '}' in nested group";
                        return Err(self.lexer.error(text).into());
                    }
                    self.rule(rule, is_new, depth + 1)?;
                }
                self.token("}")?;
            } else {
                self.dependent(rule)?;
                while self.take_if(",")? {
                    self.dependent(rule)?;
                }
            }
        }
        if let Some((source, target)) = self.simple_parts(rule) {
            self.set(source, "variable", AUTO_VARIABLE.to_string())?;
            self.set(target, "variable", AUTO_VARIABLE.to_string())?;
            self.set(target, "transform", "create".to_string())?;
        }
        if is_new {
            self.rule_name(rule)?;
            self.token_with_comment(";")?;
        }
        Ok(())
    }

    /// The source and target of a rule that just says `source.a -> target.b`.
    fn simple_parts(&self, rule: Id) -> Option<(Id, Id)> {
        let ([source], [target]) = (&self.all(rule, "source")[..], &self.all(rule, "target")[..]) else { return None };
        let plain = |id| self.has(id, "context") && self.has(id, "element") && !self.has(id, "variable");
        let calls = self.has(*target, "parameter") || self.has(rule, "dependent") || self.has(rule, "rule");
        (plain(*source) && plain(*target) && !calls).then_some((*source, *target))
    }

    fn rule_name(&mut self, rule: Id) -> Result<()> {
        if self.lexer.is_constant() {
            let is_string = self.lexer.is_string();
            return self.read(rule, "name", |p| match is_string {
                true => Ok(p.constant("ruleName")?.map(|n| n.replace('-', ""))),
                false => p.take(),
            });
        }
        let sources = self.all(rule, "source");
        let ([source], true) = (&sources[..], sources.first().is_some_and(|s| self.has(*s, "element"))) else {
            return Err(self.lexer.error("Complex rules must have an explicit name").into());
        };
        let elements = self.all(*source, "element").into_iter();
        let elements: Vec<&str> = elements.map(|e| self.tree[e].value.as_deref().unwrap_or("null")).collect();
        let type_name = capitalize(self.value(*source, "type").unwrap_or_default());
        let name = elements.join(".") + &type_name;
        self.set(rule, "name", name).map(drop)
    }

    /// Reads the rest of `source -> target : a, b, c`, which stands for a rule for each element.
    fn identity_rules(&mut self, parent: Id, rule: Id) -> Result<()> {
        self.take()?;
        let first = self.take()?;
        let source = self.all(rule, "source")[0];
        // The rule can be without a target.
        let target = self.all(rule, "target").first().copied();
        let target = target.ok_or_else(|| Stop::Exception("Index 0 out of bounds for length 0".into()))?;
        self.fill_identity(source, target, &first)?;
        let mut others = Vec::new();
        while self.take_if(",")? {
            others.push(self.take()?);
        }
        let mut prefix = "unnamed".to_string();
        if self.lexer.is_constant() {
            prefix = match self.lexer.is_string() {
                true => self.constant("ruleName")?.unwrap_or_default().replace('-', ""),
                false => self.take()?.unwrap_or_default(),
            };
        }
        let name = |element: &Option<String>| make_id(&(prefix.clone() + element.as_deref().unwrap_or("null")));
        self.set(rule, "name", name(&first))?;
        self.token_with_comment(";")?;
        let context = |p: &Self, id| p.value(id, "context").map(str::to_string);
        let contexts = [context(self, source), context(self, target)];
        for element in &others {
            let rule = self.add(parent, "rule")?;
            self.set(rule, "name", name(element))?;
            let mut parts = [0; 2];
            for (i, part) in ["source", "target"].into_iter().enumerate() {
                parts[i] = self.add(rule, part)?;
                self.set(parts[i], "context", contexts[i].clone())?;
            }
            self.fill_identity(parts[0], parts[1], element)?;
        }
        Ok(())
    }

    fn fill_identity(&mut self, source: Id, target: Id, element: &Option<String>) -> Result<()> {
        for part in [source, target] {
            self.set(part, "element", element.clone())?;
            self.set(part, "variable", AUTO_VARIABLE.to_string())?;
        }
        self.set(target, "transform", "create".to_string()).map(drop)
    }

    fn dependent(&mut self, rule: Id) -> Result<()> {
        let dependent = self.add_here(rule, "dependent")?;
        self.read(dependent, "name", |p| p.take())?;
        self.token("(")?;
        self.parameter(dependent, false)?;
        while self.take_if(",")? {
            self.parameter(dependent, false)?;
        }
        self.token(")")
    }

    fn source(&mut self, rule: Id) -> Result<()> {
        let source = self.add_here(rule, "source")?;
        self.read(source, "context", |p| p.name())?;
        if self.value(source, "context") == Some("search") && self.has_token("(") {
            self.set_here(source, "context", "@search")?;
            self.take()?;
            let text = self.expression(true)?;
            self.read(source, "element", |_| Ok(text))?;
            self.token(")")?;
        } else {
            self.elements(source)?;
        }
        if self.take_if(":")? {
            self.read(source, "type", |p| p.take_dotted())?;
        }
        if is_integer(self.lexer.current()) {
            self.read(source, "min", |p| p.take())?;
            self.token("..")?;
            self.read(source, "max", |p| p.take())?;
        }
        if self.take_if("default")? {
            if self.take_if("(")? {
                self.read_expression(source, "defaultValue")?;
                self.token(")")?;
            } else {
                let text = self.constant("default value")?.unwrap_or_default();
                self.set_here(source, "defaultValue", &format!("'{}'", escape_fhirpath(&text)))?;
            }
        }
        if matches!(self.lexer.current(), "first" | "last" | "not_first" | "not_last" | "only_one") {
            self.read(source, "listMode", |p| p.take())?;
        }
        if self.take_if("as")? {
            self.read(source, "variable", |p| p.take())?;
        }
        for (keyword, name) in [("where", "condition"), ("check", "check"), ("log", "logMessage")] {
            if self.take_if(keyword)? {
                if self.property(source, name)?.is_none() {
                    // Own text: Java ends here.
                    self.leave_out(format!("A source has no '{name}' in FHIR {}, so '{keyword}' is left out", self.context.version));
                    self.expression(false)?;
                    continue;
                }
                self.read_expression(source, name)?;
            }
        }
        Ok(())
    }

    fn elements(&mut self, parent: Id) -> Result<()> {
        while self.take_if(".")? {
            if self.has(parent, "element") && self.property(parent, "element")?.is_some_and(|p| !p.is_list()) {
                // Own text: Java ends here.
                self.leave_out(format!("Only one element can be named here, so '{}' is left out", self.lexer.current()));
                self.name()?;
                continue;
            }
            let element = self.add_here(parent, "element")?;
            self.tree[element].value = self.name()?;
        }
        Ok(())
    }

    fn target(&mut self, rule: Id) -> Result<()> {
        let target = self.add_here(rule, "target")?;
        let mut start = self.name()?;
        // Java marks what it reads here with where it has got to.
        if self.has_token(".") {
            let context = start.take();
            self.read(target, "context", |_| Ok(context))?;
            self.elements(target)?;
        }
        let mut is_constant = false;
        let name = if self.has_token("=") {
            if start.is_some() {
                self.read(target, "context", |_| Ok(start))?;
            }
            self.token("=")?;
            is_constant = self.lexer.is_constant();
            self.take()?
        } else {
            start
        };
        if name.as_deref() == Some("(") {
            self.set_here(target, "transform", "evaluate")?;
            self.evaluated(target)?;
            self.token(")")?;
        } else if self.has_token("(") {
            self.read(target, "transform", |_| Ok(name))?;
            self.token("(")?;
            match self.value(target, "transform") {
                None => {
                    let of = "the return value of \"org.hl7.fhir.services.elementmodel.Element.getChildValue(String)\"";
                    return Err(Stop::Exception(null_call("String.equals(Object)", of)));
                }
                Some("evaluate") => {
                    self.parameter(target, true)?;
                    self.token(",")?;
                    self.evaluated(target)?;
                }
                Some(_) => {
                    while !self.has_token(")") {
                        self.parameter(target, true)?;
                        if !self.has_token(")") {
                            self.token(",")?;
                        }
                    }
                }
            }
            self.token(")")?;
        } else if let Some(mut name) = name {
            if !self.has(target, "context") {
                self.set_here(target, "context", &name)?;
            } else {
                self.set_here(target, "transform", "copy")?;
                if is_constant {
                    let parameter = self.add_here(target, "parameter")?;
                    self.set_constant(parameter, &name)?;
                } else {
                    while self.has_token(".") {
                        name += &self.take()?.unwrap_or("null".into());
                        name += &self.take()?.unwrap_or("null".into());
                    }
                    let parameter = self.add_here(target, "parameter")?;
                    self.set(parameter, "valueId", name)?;
                }
            }
        }
        if self.take_if("as")? {
            self.read(target, "variable", |p| p.take())?;
        }
        while matches!(self.lexer.current(), "first" | "last" | "share" | "collate") {
            let is_share = self.has_token("share");
            self.read(target, "listMode", |p| p.take())?;
            if is_share {
                self.read(target, "listRuleId", |p| p.take())?;
            }
        }
        Ok(())
    }

    /// Reads an expression as a parameter.
    fn evaluated(&mut self, target: Id) -> Result<()> {
        let text = self.expression(true)?;
        let parameter = self.add_here(target, "parameter")?;
        self.set(parameter, "valueString", text).map(drop)
    }

    fn parameter(&mut self, holder: Id, is_target: bool) -> Result<()> {
        let is_r5 = self.value_id == "valueId";
        let name = if is_r5 || is_target { "parameter" } else { "variable" };
        let is_translate = is_target && self.value(holder, "transform") == Some("translate");
        let is_map = |p: &Self| is_translate && p.all(holder, name).len() == 2;
        let parameter = self.add_here(holder, name)?;
        if !self.lexer.is_constant() {
            let id = self.make(parameter, self.value_id)?;
            self.tree[id].value = self.take()?;
        } else if self.lexer.is_string() {
            let text = self.constant("??")?.unwrap_or_default();
            let refers = is_map(self) && text.starts_with('#');
            self.set(parameter, if is_r5 || refers { "valueString" } else { "value" }, text)?;
        } else {
            if is_r5 {
                let token = self.take()?.unwrap_or_default();
                self.set_constant(parameter, &token)?;
            } else {
                let id = self.make(parameter, "value")?;
                let token = self.take()?.unwrap_or_default();
                let plain = is_integer(&token) || is_decimal(&token, false, true) || matches!(&*token, "true" | "false");
                let text = if plain { token } else { self.lexer.unquote(&token)? };
                self.tree[id].value = Some(text);
            }
        }
        if !is_map(self) {
            return Ok(());
        }
        let map = ["valueString", "value", "valueId"].into_iter().find_map(|name| self.child(parameter, name));
        let reference = map.and_then(|m| self.tree[m].value.clone()).filter(|v| v.starts_with('#'));
        if let (Some(map), Some(reference)) = (map, reference) {
            let extension = self.add(map, "extension")?;
            self.set(extension, "url", REFERENCES_CONTAINED.to_string())?;
            let value = self.make(extension, "valueReference")?;
            self.set(value, "reference", reference)?;
        }
        Ok(())
    }

    fn set_constant(&mut self, parameter: Id, token: &str) -> Result<()> {
        let (name, value) = match token {
            t if is_integer(t) => ("valueInteger", token.to_string()),
            t if is_decimal(t, false, true) => ("valueDecimal", token.to_string()),
            "true" | "false" => ("valueBoolean", token.to_string()),
            _ => ("valueString", self.lexer.unquote(token)?),
        };
        self.set(parameter, name, value).map(drop)
    }
}
