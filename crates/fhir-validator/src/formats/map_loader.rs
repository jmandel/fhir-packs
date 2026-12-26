//! Reads maps in the mapping language that are to be loaded, not validated. Java has other parsers for that than its
//! `FmlParser`: `StructureMapTools` for R5 and R6, and a `StructureMapUtilities` each for R4 and R4B. They read into
//! its models, whose enumerations refuse unknown codes at once, and differ in what they take.

use crate::characters::JavaText;
use super::fml::{make_id, Result, Stop, Tokens, AUTO_VARIABLE, REFERENCES_CONTAINED};
use crate::convert::Release;
use crate::enumerations;
use crate::fhirpath::lexer::Lexer;
use crate::fhirpath::text::{capitalize, escape_fhirpath, is_decimal, is_integer, ParseNumber};
use crate::json::Node;
use crate::signatures::null_call;
use crate::tree;

/// The map as a resource of a version of FHIR: R4, R4B, or the one after.
pub fn load(source: &str, release: Release) -> super::Result<Node> {
    let lexer = Lexer::for_map(source).map_err(|e| e.message)?;
    if lexer.done() {
        return Err(lexer.error("Map Input cannot be empty").message);
    }
    let mut loader = Loader { lexer, release: if release > Release::R4B { Release::R6 } else { release } };
    let map = if loader.is_old() { loader.old_map() } else { loader.map() };
    map.map_err(|e| match e {
        Stop::Syntax(e, _) | Stop::Exception(e) | Stop::Fatal(e) => e,
    })
}

struct Loader {
    lexer: Lexer,
    release: Release,
}

impl Tokens for Loader {
    fn lexer(&self) -> &Lexer {
        &self.lexer
    }

    fn lexer_mut(&mut self) -> &mut Lexer {
        &mut self.lexer
    }

    fn lexer_class(&self) -> &'static str {
        match self.release {
            Release::R4 => "org.hl7.fhir.r4.fhirpath.FHIRLexer",
            Release::R4B => "org.hl7.fhir.r4b.fhirpath.FHIRLexer",
            _ => "org.hl7.fhir.services.fhirpath.FHIRLexer",
        }
    }
}

type Text = Option<String>;

/// Java's models take an empty text for none.
fn put(node: &mut Node, name: &str, value: Text) {
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        tree::set(node, name, tree::string(&value));
    }
}

fn put_list(node: &mut Node, name: &str, items: Vec<Node>) {
    if !items.is_empty() {
        tree::set(node, name, tree::array(items));
    }
}

fn text<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    node.str_at(name)
}

fn draft() -> Node {
    tree::with(&[("resourceType", tree::string("StructureMap"))])
}

/// The groups of a concept map: source, target, how codes without a mapping are treated, and the mappings.
#[derive(Default)]
struct ConceptGroup {
    source: String,
    target: Text,
    unmapped: bool,
    elements: Vec<Node>,
}

fn concept_group<'a>(groups: &'a mut Vec<ConceptGroup>, source: &str, target: Option<&str>) -> &'a mut ConceptGroup {
    let has_target = |g: &ConceptGroup| g.target.as_ref().is_some_and(|t| !t.is_empty());
    let fits = |g: &ConceptGroup| g.source == source && (!has_target(g) || target.is_none() || g.target.as_deref() == target);
    let at = groups.iter().position(fits).unwrap_or_else(|| {
        groups.push(ConceptGroup { source: source.to_string(), ..ConceptGroup::default() });
        groups.len() - 1
    });
    let group = &mut groups[at];
    if !has_target(group) && target.is_some() {
        group.target = target.map(str::to_string);
    }
    group
}

impl Loader {
    /// Whether it is one of the parsers for R4 and R4B.
    fn is_old(&self) -> bool {
        self.release < Release::R5
    }

    fn class(&self, name: &str) -> String {
        let package = match self.release {
            Release::R4 => "org.hl7.fhir.r4.model",
            Release::R4B => "org.hl7.fhir.r4b.model",
            _ => "org.hl7.fhir.model.core",
        };
        format!("the return value of \"{package}.{name}()\"")
    }

    /// A code, which the enumeration of its element has to have.
    fn code_of(&self, path: &str, code: Text) -> Result<Text> {
        let Some(code) = code.filter(|c| !c.is_empty()) else { return Ok(None) };
        match enumerations::find(path, self.release) {
            Some((kind, known)) if !known.contains(&code.as_str()) => Err(Stop::Exception(format!("Unknown {kind} code '{code}'"))),
            _ => Ok(Some(code)),
        }
    }

    fn null<T>(&self, method: &str, of: &str) -> Result<T> {
        Err(Stop::Exception(null_call(method, of)))
    }

    /// Whether the token is a comment for the parser for R4. The lexer keeps all comments for itself, but `///`
    /// is a token everywhere.
    fn has_comment(&self) -> bool {
        self.release == Release::R4 && !self.lexer.done() && self.lexer.current().starts_with("//")
    }

    fn skip_comments(&mut self) -> Result<()> {
        while self.has_comment() {
            self.lexer.next()?;
        }
        Ok(())
    }

    /// The comment at a place where one of these parsers takes one.
    fn comment(&mut self) -> Result<Text> {
        if self.release != Release::R4 {
            return Ok(self.first_comment());
        }
        if !self.has_comment() {
            return Ok(None);
        }
        let token = self.lexer.take()?;
        Ok(Some(token[2..].java_trim().to_string()))
    }

    fn map(&mut self) -> Result<Node> {
        let mut map = draft();
        if self.take_if("map")? {
            put(&mut map, "url", self.constant("url")?);
            self.token("=")?;
            put(&mut map, "name", self.constant("name")?);
            put(&mut map, "description", self.all_comments());
            put(&mut map, "status", Some("draft".into()));
        }
        while self.take_if("///")? {
            let field = self.take_dotted()?.unwrap_or_default();
            self.token("=")?;
            match field.as_str() {
                "url" | "name" | "title" | "version" => {
                    let value = self.constant(&field)?;
                    tree::remove(&mut map, &field);
                    put(&mut map, &field, value);
                }
                "status" => {
                    let code = self.constant("status")?;
                    tree::remove(&mut map, "status");
                    put(&mut map, "status", self.code_of("StructureMap.status", code)?);
                }
                "description" => {
                    self.is_string()?;
                    tree::remove(&mut map, "description");
                    let value = self.lexer.take_markdown("description")?;
                    put(&mut map, "description", Some(value));
                }
                "experimental" => {
                    let value = if self.is_string()? {
                        self.constant("experimental")?.as_deref() == Some("true")
                    } else if self.take_if("true")? {
                        true
                    } else {
                        self.token("false")?;
                        false
                    };
                    tree::set(&mut map, "experimental", tree::boolean(value));
                }
                _ => drop(self.constant("nothing")?),
            }
        }
        let id = text(&map, "name").map(make_id);
        put(&mut map, "id", id);
        if text(&map, "status").is_none() {
            put(&mut map, "status", Some("draft".into()));
        }
        if text(&map, "description").is_none() {
            let title = text(&map, "title").map(str::to_string);
            put(&mut map, "description", title);
        }
        let mut contained = Vec::new();
        while self.has_token("conceptmap") {
            contained.push(self.concept_map(text(&map, "status"))?);
        }
        self.structures(&mut map)?;
        while self.has_token("conceptmap") {
            contained.push(self.concept_map(text(&map, "status"))?);
        }
        put_list(&mut map, "contained", contained);
        let mut constants = Vec::new();
        while self.take_if("let")? {
            let mut constant = tree::object();
            put(&mut constant, "name", self.take()?);
            self.token("=")?;
            put(&mut constant, "value", self.expression(false)?);
            self.skip_token(";")?;
            constants.push(constant);
        }
        put_list(&mut map, "const", constants);
        self.groups(&mut map)?;
        Ok(map)
    }

    /// The narrative with the source, which the one for R4 adds, is left out.
    fn old_map(&mut self) -> Result<Node> {
        let mut map = draft();
        self.skip_comments()?;
        self.token("map")?;
        let url = self.constant("url")?;
        if self.release == Release::R4 {
            put(&mut map, "id", url.as_ref().map(|u| u.rsplit('/').next().unwrap_or(u).to_string()));
        }
        put(&mut map, "url", url);
        self.token("=")?;
        put(&mut map, "name", self.constant("name")?);
        if self.release == Release::R4B {
            put(&mut map, "description", self.all_comments());
        }
        self.skip_comments()?;
        let mut contained = Vec::new();
        while self.has_token("conceptmap") {
            contained.push(self.concept_map(Some("draft"))?);
        }
        put_list(&mut map, "contained", contained);
        self.structures(&mut map)?;
        self.groups(&mut map)?;
        Ok(map)
    }

    fn structures(&mut self, map: &mut Node) -> Result<()> {
        let mut structures = Vec::new();
        while self.has_token("uses") {
            structures.push(self.uses()?);
        }
        put_list(map, "structure", structures);
        let mut imports = Vec::new();
        while self.take_if("imports")? {
            imports.extend(self.constant("url")?.filter(|u| !u.is_empty()).map(|u| tree::string(&u)));
            self.skip_token(";")?;
            if self.is_old() {
                self.comment()?;
                self.skip_comments()?;
            }
        }
        put_list(map, "import", imports);
        Ok(())
    }

    fn groups(&mut self, map: &mut Node) -> Result<()> {
        let mut groups = Vec::new();
        while !self.lexer.done() {
            groups.push(self.group()?);
        }
        put_list(map, "group", groups);
        Ok(())
    }

    fn concept_map(&mut self, status: Option<&str>) -> Result<Node> {
        self.token("conceptmap")?;
        let id = self.constant("map id")?;
        if id.as_ref().is_some_and(|v| v.starts_with('#')) {
            return Err(self.lexer.error("Concept Map identifier must start with #").into());
        }
        let mut map = tree::with(&[("resourceType", tree::string("ConceptMap"))]);
        put(&mut map, "id", id);
        put(&mut map, "status", status.map(str::to_string));
        self.token("{")?;
        self.skip_comments()?;
        let mut prefixes = Vec::new();
        while self.take_if("prefix")? {
            let name = self.take()?;
            self.token("=")?;
            prefixes.push((name, self.constant("prefix url")?.unwrap_or_default()));
        }
        let mut groups = Vec::new();
        while self.take_if("unmapped")? {
            self.token("for")?;
            let source = self.prefix(&prefixes)?;
            let group = concept_group(&mut groups, &source, None);
            self.token("=")?;
            match self.take()?.as_deref() {
                None => return self.null("String.equals(Object)", "\"v\""),
                Some("provided") => group.unmapped = true,
                Some(_) => return Err(self.lexer.error("Only unmapped mode PROVIDED is supported at this time").into()),
            }
        }
        while !self.has_token("}") {
            self.mapping(&prefixes, &mut groups)?;
        }
        self.token("}")?;
        let mode = if self.is_old() { "provided" } else { "use-source-code" };
        let node = |g: ConceptGroup| {
            let mut group = tree::object();
            put(&mut group, "source", Some(g.source));
            put(&mut group, "target", g.target);
            put_list(&mut group, "element", g.elements);
            if g.unmapped {
                tree::set(&mut group, "unmapped", tree::with(&[("mode", tree::string(mode))]));
            }
            group
        };
        put_list(&mut map, "group", groups.into_iter().map(node).collect());
        Ok(map)
    }

    fn mapping(&mut self, prefixes: &[(Text, String)], groups: &mut Vec<ConceptGroup>) -> Result<()> {
        let source = self.prefix(prefixes)?;
        self.token(":")?;
        let code = self.code()?;
        let (name, relation) = self.relation()?;
        let is_unmatched = relation == "unmatched";
        let target = if is_unmatched { String::new() } else { self.prefix(prefixes)? };
        let group = concept_group(groups, &source, Some(&target));
        let mut element = tree::object();
        put(&mut element, "code", self.mapped_code(code, "SourceElementComponent")?);
        let mut to = tree::with(&[(name, tree::string(relation))]);
        if !is_unmatched {
            self.token(":")?;
            let code = self.take()?;
            put(&mut to, "code", self.mapped_code(code, "TargetElementComponent")?);
        }
        if self.is_old() {
            put(&mut to, "comment", self.comment()?);
        }
        tree::set(&mut element, "target", tree::array(vec![to]));
        group.elements.push(element);
        Ok(())
    }

    fn mapped_code(&self, code: Text, class: &str) -> Result<Text> {
        match code.filter(|c| !c.is_empty()) {
            None => self.null("String.startsWith(String)", &self.class(&format!("ConceptMap${class}.getCode"))),
            Some(c) if c.starts_with('"') => Ok(Some(self.lexer.unquote(&c)?)),
            c => Ok(c),
        }
    }

    /// The element for how two codes relate, and its code.
    fn relation(&mut self) -> Result<(&'static str, &'static str)> {
        let Some(token) = self.take()? else { return self.null("String.equals(Object)", "\"token\"") };
        let (name, code, what) = if self.is_old() {
            let code = match token.as_str() {
                "-" => "relatedto",
                "=" => "equal",
                "==" => "equivalent",
                "!=" => "disjoint",
                "--" => "unmatched",
                "<=" => "wider",
                "<-" => "subsumes",
                ">=" => "narrower",
                ">-" => "specializes",
                "~" => "inexact",
                _ => "",
            };
            ("equivalence", code, "equivalence")
        } else {
            let code = match token.as_str() {
                "-" => "related-to",
                "==" => "equivalent",
                "!=" => "not-related-to",
                "<=" => "source-is-narrower-than-target",
                ">=" => "source-is-broader-than-target",
                _ => "",
            };
            ("relationship", code, "relationship")
        };
        if code.is_empty() {
            return Err(self.lexer.error(&format!("Unknown {what} token '{token}'")).into());
        }
        Ok((name, code))
    }

    fn prefix(&mut self, prefixes: &[(Text, String)]) -> Result<String> {
        let name = self.take()?;
        if let Some((_, url)) = prefixes.iter().rev().find(|(p, _)| *p == name) {
            return Ok(url.clone());
        }
        let name = name.as_deref().unwrap_or("null");
        Err(self.lexer.error(&format!("Unknown prefix '{name}'")).into())
    }

    fn uses(&mut self) -> Result<Node> {
        let before = if self.is_old() { None } else { self.all_comments() };
        self.token("uses")?;
        let mut structure = tree::object();
        put(&mut structure, "url", self.constant("url")?);
        if self.take_if("alias")? {
            put(&mut structure, "alias", self.take()?);
        }
        put(&mut structure, "documentation", before);
        self.token("as")?;
        if self.is_old() {
            let mode = self.take()?;
            put(&mut structure, "mode", self.code_of("StructureMap.structure.mode", mode)?);
            self.skip_token(";")?;
            put(&mut structure, "documentation", self.comment()?);
            self.skip_comments()?;
            return Ok(structure);
        }
        self.need_token("String.equals(Object)")?;
        let mode = self.lexer.current().to_string();
        if !matches!(mode.as_str(), "source" | "queried" | "target" | "produced") {
            let text = format!("Found '{mode}' expecting 'source', 'queried', 'target' or 'produced'");
            return Err(self.lexer.error(&text).into());
        }
        self.token_with_comment(&mode)?;
        put(&mut structure, "mode", Some(mode));
        Ok(structure)
    }

    fn group(&mut self) -> Result<Node> {
        let mut group = tree::object();
        if self.release != Release::R4 {
            put(&mut group, "documentation", self.all_comments());
        }
        self.token("group")?;
        let mut mode = self.is_old().then_some("none");
        if self.take_if("for")? {
            mode = Some("types");
            if self.take_if("type")? {
                self.token("+")?;
                mode = Some("type-and-types");
            }
            self.token("types")?;
        }
        put(&mut group, "name", self.take()?);
        let mut inputs = Vec::new();
        let is_new = self.take_if("(")?;
        if is_new {
            while !self.has_token(")") {
                if self.lexer.done() {
                    // Java goes on for ever.
                    break;
                }
                inputs.push(self.input(true)?);
                self.take_if(",")?;
            }
            self.take()?;
        }
        if self.take_if("extends")? {
            put(&mut group, "extends", self.take()?);
        }
        if is_new {
            if self.is_old() {
                mode = Some("none");
            }
            if self.take_if("<")? {
                self.token("<")?;
                if self.take_if("types")? {
                    mode = Some("types");
                } else {
                    self.token("type")?;
                    self.token("+")?;
                    mode = Some("type-and-types");
                }
                self.token(">")?;
                self.token(">")?;
            }
            self.token("{")?;
        }
        put(&mut group, "typeMode", mode.map(str::to_string));
        self.skip_comments()?;
        if !is_new {
            while self.has_token("input") {
                inputs.push(self.input(false)?);
            }
        }
        put_list(&mut group, "input", inputs);
        let mut rules = Vec::new();
        while !self.has_token(if is_new { "}" } else { "endgroup" }) {
            if self.lexer.done() {
                return Err(self.lexer.error("premature termination expecting 'endgroup'").into());
            }
            self.rule(&mut rules, is_new, 1)?;
        }
        put_list(&mut group, "rule", rules);
        self.lexer.next()?;
        if is_new {
            self.take_if(";")?;
        }
        self.skip_comments()?;
        Ok(group)
    }

    fn input(&mut self, is_new: bool) -> Result<Node> {
        let path = "StructureMap.group.input.mode";
        let mut input = tree::object();
        if is_new {
            let mode = self.take()?;
            put(&mut input, "mode", self.code_of(path, mode)?);
        } else {
            self.token("input")?;
        }
        put(&mut input, "name", self.take()?);
        if self.take_if(":")? {
            put(&mut input, "type", self.take()?);
        }
        if !is_new {
            self.token("as")?;
            let mode = self.take()?;
            put(&mut input, "mode", self.code_of(path, mode)?);
            let comment = if self.is_old() { self.comment()? } else { self.all_comments() };
            put(&mut input, "documentation", comment);
            self.skip_token(";")?;
            self.skip_comments()?;
        }
        Ok(input)
    }

    /// Reads a rule. One that stands for several gives several.
    fn rule(&mut self, rules: &mut Vec<Node>, is_new: bool, depth: usize) -> Result<()> {
        self.check_depth(depth)?;
        let mut rule = tree::object();
        if !is_new {
            put(&mut rule, "name", self.take_dotted()?);
            self.token(":")?;
            self.token("for")?;
        } else if self.release != Release::R4 {
            let comment = if self.is_old() { self.first_comment() } else { self.all_comments() };
            put(&mut rule, "documentation", comment);
        }
        let mut sources = vec![self.source()?];
        while self.take_if(",")? {
            sources.push(self.source()?);
        }
        let mut targets = Vec::new();
        if self.take_if(if is_new { "->" } else { "make" })? {
            targets.push(self.target()?);
            while self.take_if(",")? {
                targets.push(self.target()?);
            }
        }
        if !self.is_old() && self.take_if(":")? {
            return self.identity_rules(rules, rule, sources, targets);
        }
        if self.take_if("then")? {
            if self.take_if("{")? {
                if self.release == Release::R4 {
                    put(&mut rule, "documentation", self.comment()?);
                    self.skip_comments()?;
                }
                let mut inner = Vec::new();
                while !self.has_token("}") {
                    if self.lexer.done() {
                        return Err(self.lexer.error("premature termination expecting '}' in nested group").into());
                    }
                    self.rule(&mut inner, is_new, depth + 1)?;
                }
                self.token("}")?;
                put_list(&mut rule, "rule", inner);
            } else {
                let mut dependents = vec![self.dependent()?];
                while self.take_if(",")? {
                    dependents.push(self.dependent()?);
                }
                put_list(&mut rule, "dependent", dependents);
            }
        } else if self.release == Release::R4 {
            put(&mut rule, "documentation", self.comment()?);
        }
        if self.release == Release::R4B && text(&rule, "documentation").is_none() {
            put(&mut rule, "documentation", self.first_comment());
        }
        let has_element = |n: &Node| text(n, "element").is_some() || !n.list("element").is_empty();
        let is_plain = |n: &Node| text(n, "context").is_some() && has_element(n) && text(n, "variable").is_none();
        let calls = !rule.list("dependent").is_empty() || !rule.list("rule").is_empty();
        if let ([source], [target]) = (&mut sources[..], &mut targets[..]) {
            if is_plain(source) && is_plain(target) && target.list("parameter").is_empty() && !calls {
                put(source, "variable", Some(AUTO_VARIABLE.into()));
                put(target, "variable", Some(AUTO_VARIABLE.into()));
                put(target, "transform", Some("create".into()));
            }
        }
        if is_new {
            let name = if self.lexer.is_constant() {
                self.given_name()?
            } else {
                let [source] = &sources[..] else { return Err(self.nameless()) };
                if !has_element(source) {
                    return Err(self.nameless());
                }
                let type_name = text(source, "type").unwrap_or_default();
                Some(match text(source, "element") {
                    Some(element) if type_name.is_empty() => element.to_string(),
                    Some(element) => format!("{element}-{type_name}"),
                    None => tree::texts(source, "element").join(".") + &capitalize(type_name),
                })
            };
            put(&mut rule, "name", name);
            if self.is_old() { self.token(";")? } else { self.token_with_comment(";")? }
        }
        put_list(&mut rule, "source", sources);
        put_list(&mut rule, "target", targets);
        self.skip_comments()?;
        rules.push(rule);
        Ok(())
    }

    fn nameless(&self) -> Stop {
        self.lexer.error("Complex rules must have an explicit name").into()
    }

    fn given_name(&mut self) -> Result<Text> {
        if !self.is_string()? {
            return self.take();
        }
        let name = self.constant("ruleName")?;
        Ok(if self.is_old() { name } else { name.map(|n| n.replace('-', "")) })
    }

    /// Reads the rest of `source -> target : a, b, c`, which stands for a rule for each element.
    fn identity_rules(&mut self, rules: &mut Vec<Node>, mut rule: Node, mut sources: Vec<Node>, mut targets: Vec<Node>) -> Result<()> {
        let mut elements = vec![self.take()?];
        while self.take_if(",")? {
            elements.push(self.take()?);
        }
        let prefix = if self.lexer.is_constant() { self.given_name()?.unwrap_or_default() } else { "unnamed".into() };
        self.token_with_comment(";")?;
        if targets.is_empty() {
            targets.push(tree::object());
        }
        let context = |part: &Node| {
            let mut new = tree::object();
            put(&mut new, "context", text(part, "context").map(str::to_string));
            new
        };
        let (source, target) = (context(&sources[0]), context(&targets[0]));
        let fill = |part: &mut Node, element: &Text| {
            let element = element.iter().filter(|e| !e.is_empty()).map(|e| tree::string(e));
            let all = part.list("element").iter().cloned().chain(element).collect();
            put_list(part, "element", all);
            put(part, "variable", Some(AUTO_VARIABLE.into()));
        };
        for (i, element) in elements.iter().enumerate() {
            if i > 0 {
                (rule, sources, targets) = (tree::object(), vec![source.clone()], vec![target.clone()]);
            }
            fill(&mut sources[0], element);
            fill(&mut targets[0], element);
            put(&mut targets[0], "transform", Some("create".into()));
            put(&mut rule, "name", Some(make_id(&(prefix.clone() + element.as_deref().unwrap_or("null")))));
            put_list(&mut rule, "source", std::mem::take(&mut sources));
            put_list(&mut rule, "target", std::mem::take(&mut targets));
            rules.push(std::mem::replace(&mut rule, tree::object()));
        }
        Ok(())
    }

    fn dependent(&mut self) -> Result<Node> {
        let mut dependent = tree::object();
        put(&mut dependent, "name", self.take()?);
        self.token("(")?;
        let mut items = Vec::new();
        loop {
            if self.is_old() {
                items.extend(self.take()?.filter(|v| !v.is_empty()).map(|v| tree::string(&v)));
            } else {
                items.push(self.parameter()?);
            }
            if !self.take_if(",")? {
                break;
            }
        }
        self.token(")")?;
        put_list(&mut dependent, if self.is_old() { "variable" } else { "parameter" }, items);
        Ok(dependent)
    }

    /// The names after the dots: one for R4 and R4B, any number for later versions.
    fn elements(&mut self, part: &mut Node) -> Result<()> {
        if self.is_old() {
            if self.take_if(".")? {
                put(part, "element", self.take()?);
            }
            return Ok(());
        }
        let mut names = Vec::new();
        while self.take_if(".")? {
            names.extend(self.name()?.filter(|n| !n.is_empty()).map(|n| tree::string(&n)));
        }
        put_list(part, "element", names);
        Ok(())
    }

    fn source(&mut self) -> Result<Node> {
        let mut source = tree::object();
        let Some(context) = self.take()? else {
            return self.null("String.equals(Object)", &self.class("StructureMap$StructureMapGroupRuleSourceComponent.getContext"));
        };
        if context == "search" && self.take_if("(")? {
            put(&mut source, "context", Some("@search".into()));
            let text = self.expression(self.is_old())?;
            if self.is_old() {
                put(&mut source, "element", text);
            } else {
                put_list(&mut source, "element", text.iter().map(|t| tree::string(t)).collect());
            }
            self.token(")")?;
        } else {
            put(&mut source, "context", Some(context));
            self.elements(&mut source)?;
        }
        let has_type = self.take_if(":")?;
        if has_type {
            put(&mut source, "type", self.take_dotted()?);
        }
        let ends = matches!(self.lexer.current(), "as" | "first" | "last" | "not_first" | "not_last" | "only_one" | "default");
        if if self.is_old() { has_type && !ends } else { is_integer(self.lexer.current()) } {
            self.range(&mut source)?;
        }
        if self.take_if("default")? {
            if self.is_old() {
                put(&mut source, "defaultValueString", self.constant("default value")?);
            } else if self.take_if("(")? {
                put(&mut source, "defaultValue", self.expression(false)?);
                self.token(")")?;
            } else {
                let value = self.constant("default value")?.unwrap_or_default();
                put(&mut source, "defaultValue", Some(format!("'{}'", escape_fhirpath(&value))));
            }
        }
        if matches!(self.lexer.current(), "first" | "last" | "not_first" | "not_last" | "only_one") {
            put(&mut source, "listMode", self.take()?);
        }
        if self.take_if("as")? {
            put(&mut source, "variable", self.take()?);
        }
        for (keyword, name) in [("where", "condition"), ("check", "check"), ("log", "logMessage")] {
            if self.take_if(keyword)? {
                let text = self.expression(self.is_old())?;
                put(&mut source, name, text);
            }
        }
        Ok(source)
    }

    fn range(&mut self, source: &mut Node) -> Result<()> {
        let min = self.lexer.shown().to_string();
        if !is_integer(&min) {
            return Err(self.lexer.error(&format!("Found {min} expecting an integer")).into());
        }
        self.lexer.next()?;
        let number: i32 = min.parse_number().map_err(|_| Stop::Exception(format!("For input string: \"{min}\"")))?;
        tree::set(source, "min", tree::number(number));
        self.token("..")?;
        put(source, "max", self.take()?);
        Ok(())
    }

    fn target(&mut self) -> Result<Node> {
        let mut target = tree::object();
        let mut start = self.take()?;
        if self.has_token(".") {
            put(&mut target, "context", start.take());
            if self.is_old() {
                put(&mut target, "contextType", Some("variable".into()));
            }
            self.elements(&mut target)?;
        }
        let mut is_constant = false;
        let name = if self.has_token("=") {
            put(&mut target, "context", start);
            self.token("=")?;
            is_constant = self.lexer.is_constant();
            self.take()?
        } else {
            start
        };
        let mut parameters = Vec::new();
        if name.as_deref() == Some("(") {
            put(&mut target, "transform", Some("evaluate".into()));
            parameters.push(self.evaluated()?);
            self.token(")")?;
        } else if self.has_token("(") {
            let transform = self.code_of("StructureMap.group.rule.target.transform", name)?;
            self.token("(")?;
            if transform.as_deref() == Some("evaluate") {
                parameters.push(self.parameter()?);
                self.token(",")?;
                parameters.push(self.evaluated()?);
            } else {
                while !self.has_token(")") {
                    parameters.push(self.parameter()?);
                    if transform.as_deref() == Some("translate") && parameters.len() == 2 && !self.is_old() {
                        refer(&mut parameters[1]);
                    }
                    if !self.has_token(")") {
                        self.token(",")?;
                    }
                }
            }
            put(&mut target, "transform", transform);
            self.token(")")?;
        } else if let Some(mut name) = name {
            if !self.is_old() && text(&target, "context").is_none() {
                put(&mut target, "context", Some(name));
            } else {
                put(&mut target, "transform", Some("copy".into()));
                parameters.push(if is_constant {
                    self.value_of(&name)?
                } else {
                    while self.has_token(".") {
                        name += &self.take()?.unwrap_or("null".into());
                        name += &self.take()?.unwrap_or("null".into());
                    }
                    tree::with(&[("valueId", tree::string(&name))])
                });
            }
        }
        put_list(&mut target, "parameter", parameters);
        if self.take_if("as")? {
            put(&mut target, "variable", self.take()?);
        }
        self.list_modes(&mut target)?;
        Ok(target)
    }

    fn list_modes(&mut self, target: &mut Node) -> Result<()> {
        let is_old = self.is_old();
        let is_mode = |t: &str| matches!(t, "first" | "last" | "share") || t == if is_old { "collate" } else { "single" };
        let mut modes = Vec::new();
        while is_mode(self.lexer.current()) {
            let mode = self.lexer.take()?;
            let is_share = mode == "share";
            // The parsers for R4 and R4B take it for `last`.
            modes.push(tree::string(if mode == "collate" { "last" } else { &mode }));
            if is_share {
                let ends = matches!(self.lexer.current(), ";" | "," | "then" | "}") || is_mode(self.lexer.current());
                if !is_old && (self.lexer.done() || ends) {
                    return Err(self.lexer.error("'share' target list mode requires a listRuleId (e.g. 'share myId')").into());
                }
                put(target, "listRuleId", self.take()?);
            }
            if !is_old && is_mode(self.lexer.current()) {
                return Err(self.lexer.error("only one list mode is permitted on a target").into());
            }
        }
        put_list(target, "listMode", modes);
        Ok(())
    }

    /// An expression as a parameter.
    fn evaluated(&mut self) -> Result<Node> {
        let text = self.expression(self.is_old())?.unwrap_or_default();
        Ok(tree::with(&[("valueString", tree::string(&text))]))
    }

    fn parameter(&mut self) -> Result<Node> {
        if !self.lexer.is_constant() {
            let mut parameter = tree::object();
            put(&mut parameter, "valueId", self.take()?);
            return Ok(parameter);
        }
        if self.is_string()? {
            let text = self.constant("??")?.unwrap_or_default();
            return Ok(tree::with(&[("valueString", tree::string(&text))]));
        }
        let token = self.take()?.unwrap_or_default();
        self.value_of(&token)
    }

    /// A constant as a parameter.
    fn value_of(&self, token: &str) -> Result<Node> {
        let (name, value) = match token {
            t if is_integer(t) => ("valueInteger", tree::number(t)),
            t if is_decimal(t, false, true) => ("valueDecimal", tree::number(t)),
            "true" | "false" => ("valueBoolean", tree::boolean(token == "true")),
            _ => ("valueString", tree::string(&self.lexer.unquote(token)?)),
        };
        Ok(tree::with(&[(name, value)]))
    }
}

/// Marks a parameter with the id of a contained concept map as a reference to it.
fn refer(parameter: &mut Node) {
    let Some(id) = text(parameter, "valueString").filter(|v| v.starts_with('#')).map(tree::string) else { return };
    let reference = tree::with(&[("reference", id)]);
    let extension = tree::make_extension(REFERENCES_CONTAINED, ("valueReference", reference));
    tree::set(parameter, "_valueString", tree::with(&[("extension", tree::array(vec![extension]))]));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str, release: Release) -> String {
        load(text, release).unwrap_err()
    }

    #[test]
    fn the_first_thing_that_is_wrong_is_told() {
        let text = "map 'http://a.org/m' = 'm'\ngroup g(tgt t) { ] }";
        assert_eq!(error(text, Release::R6), "Unknown StructureMapInputModeVS code 'tgt'");
        assert_eq!(error(text, Release::R4), "Unknown StructureMapInputMode code 'tgt'");
        assert_eq!(error("/// status = 'done'\n", Release::R5), "Unknown PublicationStatus code 'done'");
        assert_eq!(error("/// url = 'http://a.org/m'\n", Release::R4B), "Error @1, 4: Found \"///\" expecting \"map\"");
        let uses = "map 'a' = 'b'\nuses 'c' as input\n";
        assert_eq!(error(uses, Release::R6), "Error @2, 18: Found 'input' expecting 'source', 'queried', 'target' or 'produced'");
        assert_eq!(error(uses, Release::R4), "Unknown StructureMapModelMode code 'input'");
        let nameless = "map 'a' = 'b'\ngroup g(source s, target t) {\n s where a -> t.a;\n}";
        assert_eq!(error(nameless, Release::R6), "Error @3, 19: Complex rules must have an explicit name");
    }

    #[test]
    fn a_map_has_the_elements_of_its_version() {
        let source = "map 'http://a.org/m' = 'm'\nuses 'http://a.org/s' as source\ngroup g(source s : A, target t) {\n s.a : B -> t.b;\n s.c as c -> t.d = translate(c, '#x', 'code') 'n-1';\n}";
        let rules = |map: &Node| map.list("group")[0].list("rule").to_vec();
        let new = load(source, Release::R5).unwrap();
        assert_eq!((text(&new, "id"), text(&new, "status")), (Some("m"), Some("draft")));
        let [simple, named] = &rules(&new)[..] else { panic!() };
        assert_eq!((text(simple, "name"), text(named, "name")), (Some("aB"), Some("n1")));
        assert_eq!(text(&simple.list("target")[0], "transform"), Some("create"));
        assert!(tree::extra(&named.list("target")[0].list("parameter")[1], "valueString").is_some());
    }

    #[test]
    fn one_rule_for_several_elements() {
        let text = "/// name = 'm'\ngroup g(source s, target t) {\n s -> t : a, b;\n}";
        let map = load(text, Release::R6).unwrap();
        let rules = map.list("group")[0].list("rule");
        let names: Vec<_> = rules.iter().filter_map(|r| r.str_at("name")).collect();
        assert_eq!(names, ["unnameda", "unnamedb"]);
        assert!(rules.iter().all(|r| r.list("source")[0].str_at("context") == Some("s") && r.list("target")[0].str_at("transform") == Some("create")));
    }
}
