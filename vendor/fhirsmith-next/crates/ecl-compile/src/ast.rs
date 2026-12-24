//! The parsed form of an expression constraint (ECL 2.2), as the ABNF has it, with what does
//! not change its meaning left out: whitespace, comments, the terms written after concept ids,
//! the brief or long spelling of an operator, letter case of keywords.

/// `expressionConstraint`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// `subExpressionConstraint`
    Sub(Sub),
    /// `refinedExpressionConstraint`: `sub : refinement`
    Refined(Sub, Box<Refinement>),
    /// `conjunctionExpressionConstraint`: two or more operands (`AND` or `,`), each a `Sub`
    /// or, the last, a `Refined` (`A OR < B : r` refines B, as the tx-ecosystem suite and Snow
    /// Owl read it)
    And(Vec<Expr>),
    /// `disjunctionExpressionConstraint`: two or more operands
    Or(Vec<Expr>),
    /// `exclusionExpressionConstraint`
    Minus(Box<Expr>, Box<Expr>),
    /// `dottedExpressionConstraint`: the focus and one or more attribute names
    Dotted(Sub, Vec<Sub>),
}

/// `subExpressionConstraint`: `[constraintOperator] focus *filter [historySupplement]`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sub {
    pub op: Option<HierOp>,
    pub focus: Focus,
    /// description and concept filter constraints, in the order written
    pub filters: Vec<FilterBlock>,
    pub history: Option<History>,
}

/// `constraintOperator`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HierOp {
    DescendantOf,
    DescendantOrSelfOf,
    ChildOf,
    ChildOrSelfOf,
    AncestorOf,
    AncestorOrSelfOf,
    ParentOf,
    ParentOrSelfOf,
    Top,
    Bottom,
}

impl HierOp {
    /// The long-syntax name (`top` and `bottom` have none in this compiler: `!!>`, `!!<`).
    pub fn name(self) -> &'static str {
        match self {
            HierOp::DescendantOf => "descendantOf",
            HierOp::DescendantOrSelfOf => "descendantOrSelfOf",
            HierOp::ChildOf => "childOf",
            HierOp::ChildOrSelfOf => "childOrSelfOf",
            HierOp::AncestorOf => "ancestorOf",
            HierOp::AncestorOrSelfOf => "ancestorOrSelfOf",
            HierOp::ParentOf => "parentOf",
            HierOp::ParentOrSelfOf => "parentOrSelfOf",
            HierOp::Top => "top",
            HierOp::Bottom => "bottom",
        }
    }
}

/// The focus of a sub expression constraint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Focus {
    Concept(String),
    Wildcard,
    Alt(AltId),
    Nested(Box<Expr>),
    /// `memberOf [fields] focus *memberFilterConstraint`
    MemberOf {
        fields: Option<FieldSelection>,
        target: Box<Focus>,
        filters: Vec<Vec<MemberFilter>>,
    },
}

/// `^ [ ... ]`: the reference set fields selected
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldSelection {
    All,
    Names(Vec<String>),
}

/// `altIdentifier`: a code in an alternate identifier scheme
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltId {
    pub scheme: String,
    pub code: String,
}

/// `eclRefinement` / `eclAttributeSet`, with the conjunctions and disjunctions of one level
/// flattened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refinement {
    Attr(Box<Attribute>),
    Group(Card, Box<Refinement>),
    And(Vec<Refinement>),
    Or(Vec<Refinement>),
}

/// `cardinality`; `max` None is `*`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Card {
    pub min: u64,
    pub max: Option<u64>,
}

impl Card {
    /// The cardinality of a constraint written without one.
    pub const DEFAULT: Card = Card { min: 1, max: None };
}

/// `eclAttribute`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub card: Card,
    pub reverse: bool,
    pub name: Sub,
    pub cmp: Comparison,
}

/// `=` or `!=`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EqOp {
    Eq,
    Ne,
}

/// `=`, `!=`, `<`, `<=`, `>`, `>=`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    pub fn text(self) -> &'static str {
        match self {
            CmpOp::Eq => "=",
            CmpOp::Ne => "!=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
        }
    }
}

impl EqOp {
    pub fn text(self) -> &'static str {
        match self {
            EqOp::Eq => "=",
            EqOp::Ne => "!=",
        }
    }
}

/// What an attribute is compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Comparison {
    Expr(EqOp, Sub),
    /// the number as written after `#`, sign included (`-1`, `2.50`)
    Number(CmpOp, String),
    String(EqOp, Vec<SearchTerm>),
    Boolean(EqOp, bool),
}

/// `typedSearchTerm` / concrete `stringValue`
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SearchTerm {
    /// a `match:` term (words normalized for description `term` filters; raw string for
    /// concrete attribute and member field string values)
    Match(String),
    /// a `wild:` pattern: `*` any characters; a literal star or backslash is written
    /// escaped by a backslash (`\*`, `\\`), as in the ECL text; quotes are unescaped
    Wild(String),
}

/// A `{{ D ... }}` or `{{ C ... }}` block: its conjuncts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterBlock {
    Description(Vec<DescFilter>),
    Concept(Vec<ConceptFilter>),
}

/// A set of concepts named in a filter: a sub expression or `( id id ... )` (one concept
/// alone is read as `Ids`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdSet {
    Sub(Box<Sub>),
    Ids(Vec<String>),
}

/// `descriptionFilter`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DescFilter {
    Term(EqOp, Vec<SearchTerm>),
    /// language codes, lower case
    Language(EqOp, Vec<String>),
    /// `typeId`; `type = syn / fsn / def` is read as the type concept ids
    TypeId(EqOp, IdSet),
    /// the dialects, each with its acceptability (one written after the set applies to each)
    Dialect(EqOp, Vec<Dialect>),
    Module(EqOp, IdSet),
    EffectiveTime(CmpOp, Vec<String>),
    /// `active = b` (`!=` read as `=` the other value)
    Active(bool),
    Id(EqOp, Vec<String>),
}

/// One dialect of a dialect filter: a reference set by id or set, or an alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialect {
    pub target: DialectTarget,
    pub acceptability: Option<Acceptability>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialectTarget {
    Id(String),
    Sub(Box<Sub>),
    /// an alias, lower case (`en-gb`)
    Alias(String),
}

/// `acceptabilitySet`, tokens resolved to their concept ids
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptability(pub Vec<String>);

/// `conceptFilter`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConceptFilter {
    /// `definitionStatusId`; `definitionStatus = primitive / defined` is read as the ids
    DefinitionStatusId(EqOp, IdSet),
    Module(EqOp, IdSet),
    EffectiveTime(CmpOp, Vec<String>),
    Active(bool),
}

/// `memberFilter`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberFilter {
    Module(EqOp, IdSet),
    EffectiveTime(CmpOp, Vec<String>),
    Active(bool),
    Field(String, FieldComparison),
}

/// What a reference set field is compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldComparison {
    Expr(EqOp, Sub),
    Number(CmpOp, String),
    String(EqOp, Vec<SearchTerm>),
    Boolean(EqOp, bool),
    Time(CmpOp, Vec<String>),
}

/// `historySupplement`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum History {
    /// `HISTORY` alone (the same as `HISTORY-MAX`)
    Default,
    Min,
    Mod,
    Max,
    /// `HISTORY (expression)`: the association reference sets to follow
    Subset(Box<Expr>),
}
