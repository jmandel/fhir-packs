//! Parsed expressions, and their text form.

use super::decimal::BigDecimal;
use super::error::Location;
use super::kept::Part;
use super::text::escape_fhirpath;
use std::fmt::Write;
use std::sync::Arc;

pub type Id = usize;

/// How many parameters a function takes.
#[derive(Debug, Clone, Copy)]
pub enum Count {
    Exactly(usize),
    Between(usize, usize),
    Either(usize, usize),
}

macro_rules! functions {
    ($($variant:ident $code:literal $count:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Function {
            /// Provided by the host.
            Custom,
            $($variant),*
        }

        impl Function {
            pub fn from_code(code: &str) -> Option<Function> {
                match code {
                    $($code => Some(Function::$variant),)*
                    // R3 spelled it this way.
                    "htmlchecks" => Some(Function::HtmlChecks),
                    _ => None,
                }
            }

            pub fn code(self) -> &'static str {
                match self {
                    Function::Custom => "?custom?",
                    $(Function::$variant => $code),*
                }
            }

            pub fn count(self) -> Option<Count> {
                match self {
                    Function::Custom => None,
                    $(Function::$variant => Some($count)),*
                }
            }
        }
    };
}

use Count::{Between, Either, Exactly};

functions! {
    Empty "empty" Exactly(0);
    Not "not" Exactly(0);
    Exists "exists" Between(0, 1);
    SubsetOf "subsetOf" Exactly(1);
    SupersetOf "supersetOf" Exactly(1);
    IsDistinct "isDistinct" Exactly(0);
    Distinct "distinct" Exactly(0);
    Count "count" Exactly(0);
    Where "where" Exactly(1);
    Select "select" Exactly(1);
    All "all" Between(0, 1);
    Repeat "repeat" Exactly(1);
    Aggregate "aggregate" Between(1, 2);
    Item "item" Exactly(1);
    As "as" Exactly(1);
    Is "is" Exactly(1);
    Single "single" Exactly(0);
    First "first" Exactly(0);
    Last "last" Exactly(0);
    Tail "tail" Exactly(0);
    Skip "skip" Exactly(1);
    Take "take" Exactly(1);
    Union "union" Exactly(1);
    Combine "combine" Exactly(1);
    Intersect "intersect" Exactly(1);
    Exclude "exclude" Exactly(1);
    Iif "iif" Between(2, 3);
    Lower "lower" Exactly(0);
    Upper "upper" Exactly(0);
    ToChars "toChars" Exactly(0);
    IndexOf "indexOf" Exactly(1);
    Substring "substring" Between(1, 2);
    StartsWith "startsWith" Exactly(1);
    EndsWith "endsWith" Exactly(1);
    Matches "matches" Exactly(1);
    MatchesFull "matchesFull" Exactly(1);
    ReplaceMatches "replaceMatches" Exactly(2);
    Contains "contains" Exactly(1);
    Replace "replace" Exactly(2);
    Length "length" Exactly(0);
    Children "children" Exactly(0);
    Descendants "descendants" Exactly(0);
    MemberOf "memberOf" Exactly(1);
    Trace "trace" Between(1, 2);
    DefineVariable "defineVariable" Between(1, 2);
    Check "check" Exactly(2);
    Today "today" Exactly(0);
    Now "now" Exactly(0);
    Resolve "resolve" Exactly(0);
    Extension "extension" Exactly(1);
    AllFalse "allFalse" Exactly(0);
    AnyFalse "anyFalse" Exactly(0);
    AllTrue "allTrue" Exactly(0);
    AnyTrue "anyTrue" Exactly(0);
    HasValue "hasValue" Exactly(0);
    Encode "encode" Exactly(1);
    Decode "decode" Exactly(1);
    Escape "escape" Exactly(1);
    Unescape "unescape" Exactly(1);
    Trim "trim" Exactly(0);
    Split "split" Exactly(1);
    Join "join" Between(0, 1);
    HtmlChecks "htmlChecks" Exactly(0);
    HtmlChecks2 "htmlChecks2" Exactly(0);
    Comparable "comparable" Exactly(1);
    OfType "ofType" Exactly(1);
    Type "type" Exactly(0);
    ToInteger "toInteger" Exactly(0);
    ToDecimal "toDecimal" Exactly(0);
    ToString "toString" Exactly(0);
    ToQuantity "toQuantity" Exactly(0);
    ToBoolean "toBoolean" Exactly(0);
    ToDateTime "toDateTime" Exactly(0);
    ToDate "toDate" Exactly(0);
    ToTime "toTime" Exactly(0);
    ConvertsToInteger "convertsToInteger" Exactly(0);
    ConvertsToDecimal "convertsToDecimal" Exactly(0);
    ConvertsToString "convertsToString" Exactly(0);
    ConvertsToQuantity "convertsToQuantity" Exactly(0);
    ConvertsToBoolean "convertsToBoolean" Exactly(0);
    ConvertsToDateTime "convertsToDateTime" Exactly(0);
    ConvertsToDate "convertsToDate" Exactly(0);
    ConvertsToTime "convertsToTime" Exactly(0);
    ConformsTo "conformsTo" Exactly(1);
    Round "round" Between(0, 1);
    Sqrt "sqrt" Exactly(0);
    Abs "abs" Exactly(0);
    Ceiling "ceiling" Exactly(0);
    Exp "exp" Exactly(0);
    Floor "floor" Exactly(0);
    Ln "ln" Exactly(0);
    Log "log" Exactly(1);
    Power "power" Exactly(1);
    Truncate "truncate" Exactly(0);
    Sort "sort" Between(0, 10);
    Coalesce "coalesce" Between(1, i32::MAX as usize);
    LowBoundary "lowBoundary" Between(0, 1);
    HighBoundary "highBoundary" Between(0, 1);
    Precision "precision" Exactly(0);
    HasTemplateIdOf "hasTemplateIdOf" Exactly(1);
    Debug "debug" Between(0, 1);
    Section "section" Either(2, 4);
    Entry "entry" Either(2, 4);
    EntryIn "entryIn" Either(1, 3);
    Resources "resources" Between(2, 3);
    ResourcesIn "resourcesIn" Between(1, 2);
    SameSubject "sameSubject" Between(0, 1);
    HasCoding "hasCoding" Between(2, 3);
    IsKnown "isKnown" Exactly(0);
    HasData "hasData" Exactly(0);
}

macro_rules! operations {
    ($($variant:ident $code:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Operation {
            $($variant),*
        }

        impl Operation {
            pub fn from_code(code: &str) -> Option<Operation> {
                match code {
                    $($code => Some(Operation::$variant),)*
                    _ => None,
                }
            }

            pub fn code(self) -> &'static str {
                match self {
                    $(Operation::$variant => $code),*
                }
            }
        }
    };
}

operations! {
    Equals "=";
    Equivalent "~";
    NotEquals "!=";
    NotEquivalent "!~";
    Greater ">";
    LessThan "<";
    GreaterOrEqual ">=";
    LessOrEqual "<=";
    Union "|";
    Or "or";
    And "and";
    Xor "xor";
    Is "is";
    As "as";
    Times "*";
    DivideBy "/";
    Plus "+";
    Minus "-";
    Concatenate "&";
    Implies "implies";
    Div "div";
    Mod "mod";
    In "in";
    Contains "contains";
    MemberOf "memberOf";
}

impl Operation {
    pub fn is_logical(self) -> bool {
        matches!(self, Operation::And | Operation::Or | Operation::Xor | Operation::Implies)
    }
}

/// A value with a unit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quantity {
    pub value: Option<BigDecimal>,
    pub comparator: Option<String>,
    pub unit: Option<String>,
    pub system: Option<String>,
    pub code: Option<String>,
}

impl Quantity {
    /// Nothing, not even a unit: what an element has that only says why there is no value.
    pub fn is_empty(&self) -> bool {
        self.value.is_none() && [&self.comparator, &self.unit, &self.system, &self.code].into_iter().all(Option::is_none)
    }
}

#[derive(Debug, Clone)]
pub enum Constant {
    /// `{}`
    Empty,
    Boolean(bool),
    /// With its text.
    Integer(i32, Arc<str>),
    /// A decimal keeps the text it was written with.
    Decimal(BigDecimal, Arc<str>),
    String(Arc<str>),
    Quantity(Arc<Quantity>),
    /// `%name` or `@date`, looked up when evaluated.
    Named(String),
}

impl Constant {
    pub fn text(&self) -> Option<String> {
        match self {
            Constant::Empty | Constant::Quantity(_) => None,
            Constant::Boolean(b) => Some(b.to_string()),
            Constant::Integer(_, text) => Some(text.to_string()),
            Constant::Decimal(_, text) | Constant::String(text) => Some(text.to_string()),
            Constant::Named(name) => Some(name.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Kind {
    Name(String),
    Function { name: String, function: Function, parameters: Vec<Id> },
    Constant(Constant),
    Group(Id),
    /// A sign, which is the node's operation, on the node's next operand.
    Unary,
}

impl Kind {
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Name(_) => "Name",
            Kind::Function { .. } => "Function",
            Kind::Constant(_) => "Constant",
            Kind::Group(_) => "Group",
            Kind::Unary => "Unary",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    /// Groups made for operator precedence have no position.
    pub start: Option<Location>,
    /// The position after the last character.
    pub end: Option<Location>,
    /// What follows the dot, or an index.
    pub inner: Option<Id>,
    /// The operator between this operand and the next.
    pub operation: Option<Operation>,
    pub next: Option<Id>,
    /// First in its chain of operators.
    pub proximal: bool,
    pub operator_start: Option<Location>,
    /// If this and what follows only depends on the resource, how far.
    pub(super) part: Option<Part>,
}

impl Node {
    pub fn name(&self) -> Option<&str> {
        match &self.kind {
            Kind::Name(name) | Kind::Function { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn function(&self) -> Option<Function> {
        match self.kind {
            Kind::Function { function, .. } => Some(function),
            _ => None,
        }
    }

    pub fn parameters(&self) -> &[Id] {
        match &self.kind {
            Kind::Function { parameters, .. } => parameters,
            _ => &[],
        }
    }

    pub fn is_name(&self, wanted: &str) -> bool {
        matches!(&self.kind, Kind::Name(name) if name == wanted)
    }

    /// The text of a constant that has one.
    pub fn constant_text(&self) -> Option<String> {
        let Kind::Constant(constant) = &self.kind else { return None };
        constant.text()
    }
}

/// An immutable expression, cheap to keep and to share between threads.
#[derive(Debug, Clone)]
pub struct Expression {
    pub(super) nodes: Arc<[Node]>,
    pub root: Id,
}

impl std::ops::Index<Id> for Expression {
    type Output = Node;
    fn index(&self, id: Id) -> &Node {
        &self.nodes[id]
    }
}

impl Expression {
    /// The constants anywhere in the expression.
    pub fn constants(&self) -> Vec<&Constant> {
        let mut found = Vec::new();
        self.find_constants(self.root, &mut found);
        found
    }

    fn find_constants<'a>(&'a self, id: Id, found: &mut Vec<&'a Constant>) {
        let node = &self[id];
        if let Kind::Constant(c) = &node.kind {
            found.push(c);
        }
        let group = if let Kind::Group(id) = &node.kind { Some(*id) } else { None };
        for id in node.next.into_iter().chain(node.inner).chain(group).chain(node.parameters().iter().copied()) {
            self.find_constants(id, found);
        }
    }

    /// The functions that are called with a text, or have one after them as an operator, and that text.
    pub fn calls_with_text(&self) -> impl Iterator<Item = (Function, &str)> {
        self.nodes.iter().filter_map(|node| {
            let (function, id) = match (&node.kind, node.operation) {
                (Kind::Function { function, parameters, .. }, _) if parameters.len() == 1 => (*function, parameters[0]),
                (_, Some(Operation::MemberOf)) => (Function::MemberOf, node.next?),
                _ => return None,
            };
            match &self[id].kind {
                Kind::Constant(Constant::String(text)) => Some((function, &**text)),
                _ => None,
            }
        })
    }

    /// Takes away brackets around the whole expression.
    pub fn without_outer_group(mut self) -> Expression {
        while let Kind::Group(inner) = self[self.root].kind {
            if self[self.root].inner.is_some() || self[self.root].operation.is_some() {
                break;
            }
            self.root = inner;
        }
        self
    }

    /// The text of a node with everything that hangs off it.
    pub fn text(&self, id: Id) -> String {
        let mut out = String::new();
        self.write(id, &mut out);
        out
    }

    /// As [`Expression::text`], without the operators that follow.
    pub fn operand_text(&self, id: Id) -> String {
        let mut out = String::new();
        self.write_operand(id, &mut out);
        out
    }

    fn write(&self, id: Id, out: &mut String) {
        self.write_operand(id, out);
        let node = &self[id];
        if matches!(node.kind, Kind::Unary) {
            return;
        }
        if let (Some(operation), Some(next)) = (node.operation, node.next) {
            let _ = write!(out, " {} ", operation.code());
            self.write(next, out);
        }
    }

    fn write_operand(&self, id: Id, out: &mut String) {
        let node = &self[id];
        match &node.kind {
            Kind::Name(name) => *out += name,
            Kind::Function { name, function, parameters } => {
                let index = *function == Function::Item;
                *out += if index { "[" } else { name };
                *out += if index { "" } else { "(" };
                for (i, p) in parameters.iter().enumerate() {
                    *out += if i > 0 { ", " } else { "" };
                    self.write(*p, out);
                }
                *out += if index { "]" } else { ")" };
            }
            Kind::Constant(constant) => write_constant(constant, node, out),
            Kind::Group(group) => {
                out.push('(');
                self.write(*group, out);
                out.push(')');
            }
            Kind::Unary => {
                *out += node.operation.map_or("", Operation::code);
                if let Some(next) = node.next {
                    self.write(next, out);
                }
                return;
            }
        }
        if let Some(inner) = node.inner {
            if self[inner].function() != Some(Function::Item) {
                out.push('.');
            }
            self.write(inner, out);
        }
    }

    /// Names the expression can end at, or `None` for each end that is not a plain name.
    pub fn distal_names(&self, id: Id) -> Vec<Option<&str>> {
        let node = &self[id];
        match (&node.kind, node.inner) {
            _ if node.operation.is_some() => vec![None],
            (_, Some(inner)) => self.distal_names(inner),
            (Kind::Group(group), _) => self.distal_names(*group),
            (Kind::Name(name), _) => vec![Some(name)],
            _ => vec![None],
        }
    }
}

fn write_constant(constant: &Constant, node: &Node, out: &mut String) {
    match constant {
        Constant::Empty => *out += "{}",
        Constant::String(text) => {
            let _ = write!(out, "'{}'", escape_fhirpath(text));
        }
        Constant::Quantity(q) => {
            *out += &q.value.as_ref().map(BigDecimal::to_plain_string).unwrap_or_default();
            if let Some(unit) = q.unit.as_ref().or(q.code.as_ref()) {
                let _ = write!(out, " '{}'", escape_fhirpath(unit));
            }
        }
        _ => *out += &escape_fhirpath(&node.constant_text().unwrap_or_default()),
    }
}

impl std::fmt::Display for Expression {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.text(self.root))
    }
}
