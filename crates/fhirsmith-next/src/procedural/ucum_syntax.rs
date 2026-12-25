//! FHIRsmith's reading of a UCUM unit (tx/library/ucum-parsers.js `Lexer`, `ExpressionParser`):
//! whether it parses, and if not the error it stops at, in its words. A unit FHIRsmith's
//! parser refuses is not a UCUM code there (cs-ucum.js `locate`, ucum-service.js `validate`);
//! the conversions themselves are left to the `ucum` crate.

/// Limits on a unit expression (ucum-parsers.js, as ExpressionParser.java has them).
const MAX_EXPONENT: i64 = 30;
const MAX_TOTAL_EXPONENT: i64 = 60;
const MAX_COMPONENTS: usize = 20;
const MAX_NESTING: usize = 10;
const MAX_TERMS: usize = 50;
/// A value quoted in a message is cut short (Utilities.truncate).
const MAX_MESSAGE_VALUE_LENGTH: usize = 100;

fn truncate(s: &str) -> String {
    let n = s.chars().count();
    if n <= MAX_MESSAGE_VALUE_LENGTH {
        s.to_owned()
    } else {
        let head: String = s.chars().take(MAX_MESSAGE_VALUE_LENGTH).collect();
        format!("{head}... ({n} chars)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Token {
    None,
    Solidus,
    Period,
    Open,
    Close,
    Annotation,
    Number,
    Symbol,
}

impl Token {
    /// The name ucum-types.js TokenType gives it.
    fn name(self) -> &'static str {
        match self {
            Token::None => "none",
            Token::Solidus => "solidus",
            Token::Period => "period",
            Token::Open => "open",
            Token::Close => "close",
            Token::Annotation => "annotation",
            Token::Number => "number",
            Token::Symbol => "symbol",
        }
    }
}

/// The character past the end (Lexer.NO_CHAR).
const NO_CHAR: char = '\0';

struct Lexer<'a> {
    code: &'a str,
    source: Vec<char>,
    index: usize,
    start: usize,
    token: Option<String>,
    kind: Token,
}

type Read<T> = Result<T, String>;

impl<'a> Lexer<'a> {
    fn new(code: &'a str) -> Read<Self> {
        let mut lexer = Lexer {
            code,
            source: code.chars().collect(),
            index: 0,
            start: 0,
            token: None,
            kind: Token::None,
        };
        lexer.consume()?;
        Ok(lexer)
    }
    /// The message of an error the lexer or parser stops at, without a position.
    fn fail(&self, message: &str) -> String {
        format!("Error processing unit '{}': {message}", truncate(self.code))
    }
    /// The message of an error at the current token (Lexer.error).
    fn error(&self, message: &str) -> String {
        self.fail(&format!("{message} at character {}", self.start + 1))
    }
    fn next_char(&mut self) -> char {
        let c = self.peek();
        self.index += 1;
        c
    }
    fn peek(&self) -> char {
        self.source.get(self.index).copied().unwrap_or(NO_CHAR)
    }
    fn finished(&self) -> bool {
        self.index == self.source.len()
    }
    fn consume(&mut self) -> Read<()> {
        self.token = None;
        self.kind = Token::None;
        self.start = self.index;
        if self.index >= self.source.len() {
            return Ok(());
        }
        let ch = self.next_char();
        let single = match ch {
            '/' => Some(Token::Solidus),
            '.' => Some(Token::Period),
            '(' => Some(Token::Open),
            ')' => Some(Token::Close),
            _ => None,
        };
        if let Some(kind) = single {
            self.token = Some(ch.to_string());
            self.kind = kind;
            return Ok(());
        }
        if ch == '{' {
            return self.annotation();
        }
        if ch == '+' || ch == '-' {
            let mut token = ch.to_string();
            while self.peek().is_ascii_digit() {
                token.push(self.next_char());
            }
            if token.len() == 1 {
                return Err(self.fail(&format!(
                    "unexpected character '{ch}' at character {}: a + or - must be followed by at least one digit",
                    self.start + 1
                )));
            }
            self.token = Some(token);
            self.kind = Token::Number;
            return Ok(());
        }
        if symbol_char(ch, true, false) {
            return self.number_or_symbol(ch);
        }
        Err(self.fail(&format!(
            "unexpected character '{ch}' at character {}",
            self.start + 1
        )))
    }
    fn annotation(&mut self) -> Read<()> {
        let mut text = String::new();
        let mut next = self.next_char();
        while next != '}' {
            // (the end first: NO_CHAR is not an ASCII character either)
            if next == NO_CHAR && self.index > self.source.len() {
                return Err(self.fail("unterminated annotation"));
            }
            if !next.is_ascii() {
                return Err(self.fail("Annotation contains non-ascii characters"));
            }
            if next == '{' {
                return Err(self.fail("an annotation can't contain '{'"));
            }
            text.push(next);
            next = self.next_char();
        }
        self.token = Some(text);
        self.kind = Token::Annotation;
        Ok(())
    }
    fn brackets(&self, ch: char, in_brackets: bool) -> Read<bool> {
        match ch {
            '[' if in_brackets => Err(self.error("Nested [")),
            '[' => Ok(true),
            ']' if !in_brackets => Err(self.error("] without [")),
            ']' => Ok(false),
            _ => Ok(in_brackets),
        }
    }
    fn number_or_symbol(&mut self, ch: char) -> Read<()> {
        let mut token = ch.to_string();
        let mut is_symbol = !ch.is_ascii_digit();
        let mut in_brackets = self.brackets(ch, false)?;
        let mut next = self.peek();
        in_brackets = self.brackets(next, in_brackets)?;
        while symbol_char(next, !is_symbol || in_brackets, in_brackets) {
            token.push(next);
            is_symbol |= next != NO_CHAR && !next.is_ascii_digit();
            self.index += 1;
            next = self.peek();
            in_brackets = self.brackets(next, in_brackets)?;
        }
        self.token = Some(token);
        self.kind = if is_symbol {
            Token::Symbol
        } else {
            Token::Number
        };
        Ok(())
    }
    fn token(&self) -> &str {
        self.token.as_deref().unwrap_or("null")
    }
    /// The token as a number (Lexer.getTokenAsInt: one that fits in 32 bits).
    fn token_as_int(&self) -> Read<i64> {
        self.token()
            .parse::<i64>()
            .ok()
            .filter(|v| i32::try_from(*v).is_ok())
            .ok_or_else(|| {
                self.error(&format!(
                    "The number '{}' is not valid",
                    truncate(self.token())
                ))
            })
    }
}

fn symbol_char(c: char, digits: bool, in_brackets: bool) -> bool {
    (digits && c.is_ascii_digit())
        || c.is_ascii_alphabetic()
        || matches!(c, '[' | ']' | '%' | '*' | '^' | '\'' | '"' | '_')
        || (in_brackets && c == '.')
}

struct Parser<'k> {
    /// Whether a symbol, a unit with or without a prefix, is a known one.
    known: &'k dyn Fn(&str) -> bool,
    components: usize,
    total_exponent: i64,
    nesting: usize,
    terms: usize,
}

impl Parser<'_> {
    fn parse(&mut self, code: &str) -> Read<()> {
        let mut lexer = Lexer::new(code)?;
        if lexer.kind == Token::None {
            return Err("The unit is empty".to_owned());
        }
        if lexer.kind == Token::Solidus {
            // <main-term> ::= "/" <term> | <term>
            self.terms += 1;
            lexer.consume()?;
        }
        self.term(&mut lexer)?;
        // every token used: a ")" that closes nothing is the token left over
        if lexer.kind != Token::None || !lexer.finished() {
            return Err(lexer.error(&format!(
                "Unexpected '{}': the unit was not parsed completely",
                truncate(lexer.token())
            )));
        }
        Ok(())
    }
    /// A term: a component, or an annotation, then an operator and the next term; one
    /// annotation can follow a component, another annotation can't follow it.
    fn term(&mut self, lexer: &mut Lexer) -> Read<()> {
        self.terms += 1;
        if self.terms > MAX_TERMS {
            return Err(lexer.error(&format!(
                "The unit expression is too complex (limit is {MAX_TERMS} terms)"
            )));
        }
        let annotation = lexer.kind == Token::Annotation;
        if annotation {
            lexer.consume()?;
        } else {
            self.component(lexer)?;
        }
        if lexer.kind != Token::None && lexer.kind != Token::Close {
            match lexer.kind {
                Token::Solidus | Token::Period => lexer.consume()?,
                Token::Annotation if annotation => {
                    return Err(lexer.error("An annotation can't follow another annotation"));
                }
                Token::Annotation => {}
                _ => return Err(lexer.error("Expected '/' or '.'")),
            }
            self.term(lexer)?;
        }
        Ok(())
    }
    fn component(&mut self, lexer: &mut Lexer) -> Read<()> {
        if matches!(lexer.kind, Token::Number | Token::Symbol) {
            self.components += 1;
            if self.components > MAX_COMPONENTS {
                return Err(lexer.error(&format!(
                    "Too many components in the unit expression (limit is {MAX_COMPONENTS})"
                )));
            }
        }
        match lexer.kind {
            Token::Number => {
                if lexer.token().starts_with(['+', '-']) {
                    return Err(lexer.error("A number can't have a sign (only an exponent can)"));
                }
                lexer.token_as_int()?;
                lexer.consume()
            }
            Token::Symbol => self.symbol(lexer),
            Token::None => {
                Err(lexer.error("unexpected end of expression looking for a symbol or a number"))
            }
            Token::Open => {
                self.nesting += 1;
                if self.nesting > MAX_NESTING {
                    return Err(lexer.error(&format!(
                        "Brackets are nested too deeply (limit is {MAX_NESTING})"
                    )));
                }
                lexer.consume()?;
                self.term(lexer)?;
                self.nesting -= 1;
                if lexer.kind == Token::Close {
                    lexer.consume()
                } else {
                    Err(lexer.error(&format!(
                        "Unexpected Token Type '{}' looking for a close bracket",
                        lexer.kind.name()
                    )))
                }
            }
            _ => Err(lexer.error("unexpected token looking for a symbol or a number")),
        }
    }
    fn symbol(&mut self, lexer: &mut Lexer) -> Read<()> {
        let symbol = lexer.token().to_owned();
        if symbol != "1" && !(self.known)(&symbol) {
            return Err(lexer.error(&format!("The unit '{}' is unknown", truncate(&symbol))));
        }
        lexer.consume()?;
        let mut exponent = 1;
        if lexer.kind == Token::Number {
            exponent = lexer.token_as_int()?;
            if !(-MAX_EXPONENT..=MAX_EXPONENT).contains(&exponent) {
                return Err(lexer.error(&format!(
                    "The exponent {exponent} is too large (limit is +/-{MAX_EXPONENT})"
                )));
            }
            lexer.consume()?;
        }
        self.total_exponent += exponent.abs();
        if self.total_exponent > MAX_TOTAL_EXPONENT {
            return Err(lexer.error(&format!(
                "The exponents in the unit expression are too large in total (limit is {MAX_TOTAL_EXPONENT})"
            )));
        }
        Ok(())
    }
}

/// The error FHIRsmith's UCUM parser stops at in `code`, or None when it parses; `known` says
/// whether a symbol (a unit, with or without a prefix) is a UCUM one.
pub(super) fn ucum_syntax_error(code: &str, known: &dyn Fn(&str) -> bool) -> Option<String> {
    Parser {
        known,
        components: 0,
        total_exponent: 0,
        nesting: 0,
        terms: 0,
    }
    .parse(code)
    .err()
}

#[cfg(test)]
mod tests {
    use super::ucum_syntax_error;

    fn error(code: &str) -> Option<String> {
        let known = |s: &str| matches!(s, "m" | "g" | "mg" | "dL" | "s" | "kg" | "[in_i]");
        ucum_syntax_error(code, &known)
    }

    #[test]
    fn units_that_parse() {
        for code in [
            "m", "m2", "mg/dL", "/s", "m.s-2", "(m.s)/kg", "m{a}", "{a}", "10", "m{a}.{b}",
            "[in_i]", "1", "/100{x}",
        ] {
            assert_eq!(error(code), None, "{code}");
        }
    }

    /// The texts of ucum-parsers.js, with the character (from 1) of the token it stops at.
    #[test]
    fn errors_as_fhirsmith_words_them() {
        for (code, text) in [
            (
                "m)",
                "Unexpected ')': the unit was not parsed completely at character 2",
            ),
            (
                "m.-2",
                "A number can't have a sign (only an exponent can) at character 3",
            ),
            (
                "m{a}{b}",
                "An annotation can't follow another annotation at character 5",
            ),
            (
                "{a}{b}",
                "An annotation can't follow another annotation at character 4",
            ),
            (
                "mg//dL",
                "unexpected token looking for a symbol or a number at character 4",
            ),
            (
                "m.",
                "unexpected end of expression looking for a symbol or a number at character 3",
            ),
            ("xx", "The unit 'xx' is unknown at character 1"),
            (
                "(m",
                "Unexpected Token Type 'none' looking for a close bracket at character 3",
            ),
            ("m]", "] without [ at character 1"),
            ("m s", "unexpected character ' ' at character 2"),
            (
                "m+",
                "unexpected character '+' at character 2: a + or - must be followed by at least one digit",
            ),
            ("m31", "The exponent 31 is too large (limit is +/-30)"),
            ("m{a", "unterminated annotation"),
            ("m(s)", "Expected '/' or '.' at character 2"),
        ] {
            let got = error(code).unwrap_or_default();
            assert!(
                got.starts_with(&format!("Error processing unit '{code}': {text}")),
                "{code}: {got}"
            );
        }
        assert_eq!(error(""), Some("The unit is empty".to_owned()));
    }

    #[test]
    fn limits() {
        let product = |n: usize| vec!["m"; n].join(".");
        assert_eq!(error(&product(20)), None);
        assert_eq!(
            error(&product(21)).as_deref(),
            Some(
                format!(
                    "Error processing unit '{}': Too many components in the unit expression (limit is 20) at character 41",
                    product(21)
                )
                .as_str()
            )
        );
        let brackets = |n: usize| format!("{}m{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(error(&brackets(10)), None);
        assert!(
            error(&brackets(11))
                .unwrap()
                .ends_with("Brackets are nested too deeply (limit is 10) at character 11")
        );
        let annotations = vec!["{a}"; 51].join(".");
        assert!(
            error(&annotations).unwrap().ends_with(
                "The unit expression is too complex (limit is 50 terms) at character 201"
            )
        );
        assert!(
            error("m30.s30.g1")
                .unwrap()
                .ends_with("The exponents in the unit expression are too large in total (limit is 60) at character 11")
        );
    }
}
