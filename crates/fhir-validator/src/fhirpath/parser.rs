//! Builds expressions from tokens, with Java's checks, error text and operator precedence.

use super::decimal::BigDecimal;
use super::error::{Location, Result};
use super::lexer::Lexer;
use super::node::{
    Constant, Count, Expression, Function, Id, Kind, Node, Operation, Quantity,
};
use super::text::{is_decimal, is_integer};
use std::sync::Arc;

/// Deepest nesting allowed, so that hostile expressions cannot overflow the stack.
const MAX_DEPTH: usize = 100;
const MAX_OPERATORS: usize = 1000;

/// Settings that affect parsing.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    pub allow_double_quotes: bool,
    /// Accepts functions that nothing defines.
    pub allow_unknown_functions: bool,
    /// Fewest and most parameters of a function the host provides.
    pub host_function: Option<&'a dyn Fn(&str) -> Option<(usize, usize)>>,
}

pub fn parse(source: &str, options: Options) -> Result<Expression> {
    let mut lexer = Lexer::new(source, options.allow_double_quotes)?;
    if lexer.done() {
        return Err(lexer.error("Path cannot be empty"));
    }
    let expression = parse_from(&mut lexer, options)?;
    if !lexer.done() {
        let found = lexer.shown();
        let text = format!("Premature ExpressionNode termination at unexpected token \"{found}\"");
        return Err(lexer.error(&text));
    }
    Ok(expression)
}

/// Parses an expression that is part of some other syntax, up to the first token that cannot belong
/// to it.
pub fn parse_from(lexer: &mut Lexer, options: Options) -> Result<Expression> {
    let mut parser = Parser { lexer, options, nodes: Vec::new() };
    let root = parser.expression(true, 0)?;
    super::kept::mark(&mut parser.nodes);
    Ok(Expression { nodes: parser.nodes.into(), root })
}

struct Parser<'a, 'b> {
    lexer: &'a mut Lexer,
    options: Options<'b>,
    nodes: Vec<Node>,
}

impl Parser<'_, '_> {
    fn add(&mut self, kind: Kind, start: Option<Location>) -> Id {
        crate::budget::look();
        self.nodes.push(Node {
            kind,
            start,
            end: start,
            inner: None,
            operation: None,
            next: None,
            proximal: false,
            operator_start: None,
            part: None,
        });
        self.nodes.len() - 1
    }

    fn found(&self, expecting: &str) -> super::Error {
        self.lexer.error(&format!("Found {} expecting {expecting}", self.lexer.shown()))
    }

    fn unary(&mut self, sign: &str, start: Location, proximal: bool) -> Id {
        let id = self.add(Kind::Unary, Some(start));
        self.nodes[id].operation = Operation::from_code(sign);
        self.nodes[id].proximal = proximal;
        id
    }

    fn expression(&mut self, proximal: bool, depth: usize) -> Result<Id> {
        if depth > MAX_DEPTH {
            let text = format!("The expression is nested too deeply (more than {MAX_DEPTH} levels)");
            return Err(self.lexer.error(&text));
        }
        let start = self.lexer.start_location();
        let mut sign = None;
        if matches!(self.lexer.current(), "-" | "+") {
            let token = self.lexer.take()?;
            sign = Some(self.unary(&token, self.lexer.location(), proximal));
        }
        if self.lexer.at_end() {
            return Err(self.lexer.error("Expression terminated unexpectedly"));
        }
        let mut result = if self.lexer.is_constant() {
            self.constant(start)?
        } else if self.lexer.is("(") {
            self.group(start, depth)?
        } else {
            self.name_or_function(start, depth)?
        };
        self.followers(result, depth)?;
        if let (Some(unary), true, true) = (sign, proximal, self.lexer.operation().is_some()) {
            // A sign belongs to its operand, not to the operators after it: -1 + 2 is (-1) + 2.
            result = self.signed_group(unary, result);
            sign = None;
        }
        self.nodes[result].proximal = proximal;
        if proximal {
            self.operators(result, depth)?;
            result = self.organise_precedence(result);
        }
        if let Some(unary) = sign {
            if proximal {
                self.nodes[unary].next = Some(result);
                self.nodes[result].proximal = false;
                return Ok(unary);
            }
            // As the operand of another operator, the sign and its operand stay one value.
            result = self.signed_group(unary, result);
        }
        Ok(result)
    }

    fn signed_group(&mut self, unary: Id, operand: Id) -> Id {
        self.nodes[unary].next = Some(operand);
        self.nodes[operand].proximal = false;
        let group = self.new_group(unary);
        self.nodes[group].start = self.nodes[unary].start;
        self.nodes[group].end = self.nodes[operand].end;
        group
    }

    fn constant(&mut self, start: Location) -> Result<Id> {
        let is_string = self.lexer.is_string();
        if !is_string && self.lexer.current().starts_with(['-', '+']) {
            return Err(self.found("a number"));
        }
        let mut end = self.lexer.location();
        let mut constant = self.read_constant()?;
        let number = match &constant {
            Constant::Integer(n, _) => Some(BigDecimal::from(i64::from(*n))),
            Constant::Decimal(n, _) => Some(n.clone()),
            _ => None,
        };
        let has_unit = self.lexer.is_string() || self.lexer.is_time_unit();
        if let (Some(value), true, false) = (number, has_unit, self.lexer.done()) {
            if !self.lexer.is_time_unit() {
                end = self.lexer.location();
            }
            constant = Constant::Quantity(Arc::new(self.unit(value)?));
        }
        let id = self.add(Kind::Constant(constant), Some(start));
        self.nodes[id].end = Some(end);
        Ok(id)
    }

    fn unit(&mut self, value: BigDecimal) -> Result<Quantity> {
        let calendar = self.lexer.is_time_unit();
        let unit = if calendar { self.lexer.take()? } else { self.lexer.take_string("units")? };
        let code = match unit.trim_end_matches('s') {
            _ if !calendar => Some(unit.as_str()),
            // Calendar years and months are not the UCUM ones.
            "year" | "month" => None,
            "week" => Some("wk"),
            "day" => Some("d"),
            "hour" => Some("h"),
            "minute" => Some("min"),
            "second" => Some("s"),
            _ => Some("ms"),
        };
        // Java's setters drop empty strings.
        let set = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
        Ok(Quantity {
            value: Some(value),
            comparator: None,
            code: code.and_then(set),
            system: code.map(|_| "http://unitsofmeasure.org".into()),
            unit: set(&unit),
        })
    }

    fn read_constant(&mut self) -> Result<Constant> {
        if self.lexer.is_string() {
            let text = self.lexer.take_string("constant");
            // Only for these does Java say where an unknown escape is.
            let text = text.map_err(|e| match e.message.starts_with("Unknown") {
                true => self.lexer.error(&e.message),
                false => e,
            });
            return Ok(Constant::String(text?.into()));
        }
        let token = self.lexer.current().to_string();
        let constant = match token.as_str() {
            "true" => Constant::Boolean(true),
            "false" => Constant::Boolean(false),
            "{}" => Constant::Empty,
            t if t.starts_with(['%', '@']) => Constant::Named(token),
            t if is_integer(t) => Constant::Integer(t.parse().unwrap_or(0), t.into()),
            t if is_decimal(t, false, false) => {
                let value = BigDecimal::parse(t).unwrap_or(BigDecimal::zero());
                Constant::Decimal(value, t.into())
            }
            t => return Err(self.lexer.error(&format!("Invalid Constant {t}"))),
        };
        self.lexer.take()?;
        Ok(constant)
    }

    fn group(&mut self, start: Location, depth: usize) -> Result<Id> {
        self.lexer.next()?;
        let inner = self.expression(true, depth + 1)?;
        if !self.lexer.is(")") {
            return Err(self.found("a \")\""));
        }
        let id = self.add(Kind::Group(inner), Some(start));
        self.nodes[id].end = Some(self.lexer.location());
        self.lexer.next()?;
        Ok(id)
    }

    fn name_or_function(&mut self, start: Location, depth: usize) -> Result<Id> {
        if !self.lexer.is_name() && !self.lexer.is_quoted_name() {
            return Err(self.found("a token name"));
        }
        let end = self.lexer.location();
        let name = if self.lexer.is_quoted_name() {
            self.lexer.take_string("Path Name")?
        } else {
            self.lexer.take()?
        };
        if name.starts_with('$') && !matches!(name.as_str(), "$this" | "$total" | "$index") {
            let text = format!("Found {name} expecting a valid token name");
            return Err(self.lexer.error(&text));
        }
        let kind = if self.lexer.is("(") {
            self.function(name, start, depth)?
        } else {
            Kind::Name(name)
        };
        let id = self.add(kind, Some(start));
        self.nodes[id].end = Some(end);
        Ok(id)
    }

    fn function(&mut self, name: String, start: Location, depth: usize) -> Result<Kind> {
        let known = Function::from_code(&name);
        let mut count = known.and_then(Function::count);
        if known.is_none() {
            let provided = self.options.host_function.and_then(|f| f(&name));
            if provided.is_none() && !self.options.allow_unknown_functions {
                let text = format!("The name {name} is not a known function name");
                return Err(self.lexer.error(&text));
            }
            count = provided.map(|(min, max)| Count::Between(min, max));
        }
        self.lexer.next()?;
        let mut parameters = Vec::new();
        while !self.lexer.is(")") {
            parameters.push(self.expression(true, depth + 1)?);
            if self.lexer.is(",") {
                self.lexer.next()?;
            } else if !self.lexer.is(")") {
                let found = self.lexer.shown();
                let text = format!(
                    "The token {found} is not expected here - either a \",\" or a \")\" expected"
                );
                return Err(self.lexer.error(&text));
            }
        }
        self.lexer.next()?;
        if let Some(count) = count {
            self.check_count(&name, count, parameters.len(), start)?;
        }
        Ok(Kind::Function { name, function: known.unwrap_or(Function::Custom), parameters })
    }

    fn check_count(&self, name: &str, count: Count, found: usize, at: Location) -> Result<()> {
        let (ok, wanted) = match count {
            Count::Exactly(n) => (found == n, n.to_string()),
            Count::Between(a, b) => ((a..=b).contains(&found), format!("between {a} and {b}")),
            Count::Either(a, b) => (found == a || found == b, format!("{a} or {b}")),
        };
        if ok {
            return Ok(());
        }
        let text = format!("The function \"{name}\" requires {wanted} parameters");
        Err(self.lexer.error_at(&text, at))
    }

    /// An index and what follows a dot.
    fn followers(&mut self, id: Id, depth: usize) -> Result<()> {
        let mut last = id;
        if self.lexer.is("[") {
            let start = self.lexer.start_location();
            self.lexer.next()?;
            let parameters = vec![self.expression(true, depth + 1)?];
            if !self.lexer.is("]") {
                let found = self.lexer.shown();
                let text = format!("The token {found} is not expected here - a \"]\" expected");
                return Err(self.lexer.error(&text));
            }
            let kind =
                Kind::Function { name: String::new(), function: Function::Item, parameters };
            let item = self.add(kind, Some(start));
            self.nodes[item].end = Some(self.lexer.location());
            self.lexer.next()?;
            self.nodes[last].inner = Some(item);
            last = item;
        }
        if self.lexer.is(".") {
            self.lexer.next()?;
            let inner = self.expression(false, depth + 1)?;
            self.nodes[last].inner = Some(inner);
        }
        Ok(())
    }

    fn operators(&mut self, first: Id, depth: usize) -> Result<()> {
        let mut last = first;
        let mut count = 0;
        while let Some(operation) = self.lexer.operation() {
            count += 1;
            if count > MAX_OPERATORS {
                let text = format!(
                    "The expression has too many operators in a row (more than {MAX_OPERATORS})"
                );
                return Err(self.lexer.error(&text));
            }
            self.nodes[last].operation = Some(operation);
            self.nodes[last].operator_start = Some(self.lexer.start_location());
            self.lexer.next()?;
            let next = self.expression(false, depth + 1)?;
            self.nodes[last].next = Some(next);
            last = next;
        }
        Ok(())
    }

    fn organise_precedence(&mut self, mut id: Id) -> Id {
        use Operation::*;
        let levels: [&[Operation]; 9] = [
            &[Times, DivideBy, Div, Mod],
            &[Plus, Minus, Concatenate],
            &[Is, As],
            &[Union],
            &[LessThan, Greater, LessOrEqual, GreaterOrEqual],
            &[Equals, Equivalent, NotEquals, NotEquivalent],
            &[In, Contains, MemberOf],
            &[And],
            &[Xor, Or],
        ];
        for level in levels {
            id = self.gather(id, level);
        }
        id
    }

    fn new_group(&mut self, inner: Id) -> Id {
        self.nodes[inner].proximal = true;
        self.add(Kind::Group(inner), None)
    }

    /// Groups each run of these operators, if the chain has any others.
    fn gather(&mut self, first: Id, level: &[Operation]) -> Id {
        let among = |p: &Self, id: Id| p.nodes[id].operation.is_some_and(|o| level.contains(&o));
        let mut operands = vec![first];
        while let Some(next) = self.nodes[operands[operands.len() - 1]].next {
            operands.push(next);
        }
        // The last operand has no operator.
        let operators = operands.len() - 1;
        let count = operands[..operators].iter().filter(|id| among(self, **id)).count();
        if count == 0 || count == operators {
            return first;
        }
        let mut result = first;
        let mut previous: Option<Id> = None;
        let mut i = 0;
        while i < operands.len() {
            let id = operands[i];
            if !among(self, id) {
                previous = Some(id);
                i += 1;
                continue;
            }
            while among(self, operands[i]) {
                i += 1;
            }
            let last = operands[i];
            i += 1;
            let group = self.new_group(id);
            let end = &mut self.nodes[last];
            let (operation, next) = (end.operation.take(), end.next.take());
            let operator_start = end.operator_start;
            let node = &mut self.nodes[group];
            (node.operation, node.next, node.operator_start) = (operation, next, operator_start);
            match previous {
                None => {
                    node.proximal = true;
                    result = group;
                }
                Some(previous) => self.nodes[previous].next = Some(group),
            }
            previous = Some(group);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str) -> String {
        match parse(source, Options::default()) {
            Ok(e) => e.to_string(),
            Err(e) => e.message,
        }
    }

    #[test]
    fn prints_expressions() {
        for (source, expected) in [
            ("a.b[0].c", "a.b[0].c"),
            ("a+b*c", "a + (b * c)"),
            ("a * b + c * d", "(a * b) + (c * d)"),
            ("a and b or c implies d", "((a and b) or c) implies d"),
            ("-1 + 2", "(-1) + 2"),
            ("5 * -2", "5 * (-2)"),
            ("name.where(use = 'official').given", "name.where(use = 'official').given"),
            ("3 days + 2 'mg'", "3 'days' + 2 'mg'"),
            ("`div`.x /* c */ ~ {}", "div.x ~ {}"),
            ("'a\\'b\\u0041'", "'a\\'bA'"),
            ("@2015-02-04T14:34:28.5Z > @T10:00", "@2015-02-04T14:34:28.5Z > @T10:00"),
            ("a is Patient or b", "(a is Patient) or b"),
            ("1.50", "1.50"),
        ] {
            assert_eq!(text(source), expected);
        }
    }

    #[test]
    fn reports_errors_with_locations() {
        for (source, expected) in [
            ("", "Error @1, 1: Path cannot be empty"),
            ("a.", "Error @1, 3: Expression terminated unexpectedly"),
            ("a.foo()", "Error @1, 7: The name foo is not a known function name"),
            ("a.count(1)", "Error @1, 3: The function \"count\" requires 0 parameters"),
            ("a.iif(1)", "Error @1, 3: The function \"iif\" requires between 2 and 3 parameters"),
            ("(a", "Error @1, 3: Found null expecting a \")\""),
            ("a(\":\")", "Error @1, 3: The name a is not a known function name"),
            ("not(\":\")", "Error @1, 7: The token : is not expected here - either a \",\" or a \")\" expected"),
            ("'abc", "Error @1, 1: Unterminated string"),
            ("'\\q'", "Error @1, 5: Unknown FHIRPath character escape \\q"),
            ("`\\q`", "Unknown FHIRPath character escape \\q"),
            ("a b", "Error @1, 4: Premature ExpressionNode termination at unexpected token \"b\""),
        ] {
            assert_eq!(text(source), expected);
        }
        assert!(text(&"(".repeat(200)).contains("nested too deeply"));
        assert!(text(&"1+".repeat(2000)).contains("too many operators"));
    }
}
