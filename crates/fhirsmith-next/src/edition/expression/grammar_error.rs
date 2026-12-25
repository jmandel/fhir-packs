//! The reason FHIRsmith's SNOMED CT expression parser (tx/sct/expressions.js
//! `SnomedExpressionParser`, constructed without a concept list, as `locate` does) gives for
//! input it cannot parse, in its words: the first rule it breaks, with its cursor ("at
//! character N", counted in UTF-16 units as JavaScript does). Only the wording comes from
//! here; whether an expression is valid is this server's parser's decision.

const MAX_TERM_LENGTH: usize = 1024;
const MAX_EXPRESSION_LENGTH: usize = 100_000;
const MAX_SCTID_LENGTH: usize = 18;
const MAX_EXPRESSION_CONCEPTS: usize = 500;
const MAX_EXPRESSION_DEPTH: usize = 100;

type Step = Result<(), String>;

struct Cursor {
    source: Vec<u16>,
    cursor: usize,
    depth: usize,
    concepts: usize,
}

impl Cursor {
    fn peek(&self) -> Option<u16> {
        self.source.get(self.cursor).copied()
    }
    fn is(&self, c: char) -> bool {
        self.peek() == Some(c as u16)
    }
    /// `peek()` as JavaScript prints it: the character, or nothing at the end.
    fn shown(&self) -> String {
        self.peek()
            .map(|u| String::from_utf16_lossy(&[u]))
            .unwrap_or_default()
    }
    fn peek_disp(&self) -> String {
        if self.cursor >= self.source.len() {
            "[n/a: overrun]".into()
        } else {
            self.shown()
        }
    }
    fn text(&self, start: usize, end: usize) -> String {
        String::from_utf16_lossy(&self.source[start..end.min(self.source.len())])
    }
    fn rule(&self, test: bool, message: impl FnOnce() -> String) -> Step {
        if test {
            Ok(())
        } else {
            Err(format!("{} at character {}", message(), self.cursor + 1))
        }
    }
    fn digit(&self) -> bool {
        self.peek()
            .is_some_and(|u| (b'0' as u16..=b'9' as u16).contains(&u))
    }
    fn ws(&mut self) {
        while self
            .peek()
            .is_some_and(|u| matches!(u, 0x20 | 0x09 | 0x0a | 0x0d))
        {
            self.cursor += 1;
        }
    }
    fn gchar(&mut self, c: char) -> bool {
        let hit = self.is(c);
        if hit {
            self.cursor += 1;
        }
        hit
    }
    fn fixed(&mut self, c: char) -> Step {
        let ok = self.gchar(c);
        self.rule(ok, || {
            format!("Expected character \"{c}\" but found {}", self.peek_disp())
        })?;
        self.ws();
        Ok(())
    }
    fn prefix(&mut self, c: char) -> Step {
        for _ in 0..3 {
            self.fixed(c)?;
        }
        self.ws();
        Ok(())
    }
    fn parse(&mut self) -> Step {
        self.rule(self.source.len() <= MAX_EXPRESSION_LENGTH, || {
            format!("The expression is longer than {MAX_EXPRESSION_LENGTH} characters")
        })?;
        self.ws();
        if self.is('=') {
            self.prefix('=')?;
        } else if self.is('<') {
            self.prefix('<')?;
        }
        self.expression_body()?;
        self.rule(self.peek().is_none(), || {
            format!(
                "Found content (\"{}\") after end of expression",
                self.peek_disp()
            )
        })
    }
    /// Focus concepts, then refinements: the top of `parse` and all of `expression`.
    fn expression_body(&mut self) -> Step {
        self.concept(false)?;
        while self.gchar('+') {
            self.concept(false)?;
        }
        if self.gchar(':') {
            self.ws();
            self.refinements()?;
        }
        Ok(())
    }
    fn concept(&mut self, allow_value: bool) -> Step {
        self.ws();
        if self.is('#') || self.is('"') {
            self.rule(allow_value, || {
                format!(
                    "A focus concept must be a concept, not a value (\"{}\")",
                    self.peek_disp()
                )
            })?;
        }
        if self.is('#') {
            self.decimal()?;
        } else if self.is('"') {
            self.string_constant()?;
        } else {
            self.concept_id()?;
        }
        self.ws();
        if self.gchar('|') {
            self.ws();
            self.term()?;
            self.ws();
            self.fixed('|')?;
            self.ws();
        }
        Ok(())
    }
    fn refinements(&mut self) -> Step {
        self.ws();
        let mut first = true;
        loop {
            if !first {
                let mark = self.cursor;
                let comma = self.gchar(',');
                self.ws();
                if !self.is('{') && !comma {
                    self.cursor = mark;
                    break;
                }
            }
            if self.is('{') {
                self.attribute_group()?;
            } else {
                self.attribute()?;
            }
            self.ws();
            first = false;
        }
        Ok(())
    }
    fn attribute_group(&mut self) -> Step {
        self.fixed('{')?;
        self.ws();
        self.attribute()?;
        while self.gchar(',') {
            self.attribute()?;
        }
        self.ws();
        self.fixed('}')?;
        self.ws();
        Ok(())
    }
    fn attribute(&mut self) -> Step {
        // attributeName
        self.ws();
        self.concept_id()?;
        self.ws();
        if self.gchar('|') {
            self.ws();
            self.term()?;
            self.ws();
            self.fixed('|')?;
            self.ws();
        }
        self.fixed('=')?;
        self.attribute_value()?;
        self.ws();
        Ok(())
    }
    fn attribute_value(&mut self) -> Step {
        self.ws();
        if self.gchar('(') {
            self.depth += 1;
            self.rule(self.depth <= MAX_EXPRESSION_DEPTH, || {
                format!("The expression nests more than {MAX_EXPRESSION_DEPTH} levels deep")
            })?;
            self.ws();
            self.expression_body()?;
            self.ws();
            self.fixed(')')?;
            self.depth -= 1;
        } else {
            self.concept(true)?;
            self.rule(!self.is(':') && !self.is('+'), || {
                format!(
                    "A refined or conjoined attribute value must be enclosed in brackets, e.g. 405813007=(85562004:272741003=24028007) (in \"{}\")",
                    self.text(0, self.source.len())
                )
            })?;
        }
        Ok(())
    }
    fn concept_id(&mut self) -> Step {
        self.concepts += 1;
        self.rule(self.concepts <= MAX_EXPRESSION_CONCEPTS, || {
            format!("The expression has more than {MAX_EXPRESSION_CONCEPTS} concepts")
        })?;
        let start = self.cursor;
        while self.digit() {
            self.cursor += 1;
            self.rule(self.cursor - start <= MAX_SCTID_LENGTH, || {
                format!("A concept id has at most {MAX_SCTID_LENGTH} digits")
            })?;
        }
        self.rule(self.cursor > start, || {
            format!(
                "Concept not found (next char = \"{}\", in \"{}\")",
                self.peek_disp(),
                self.text(0, 200)
            )
        })
    }
    fn decimal(&mut self) -> Step {
        self.fixed('#')?;
        let start = self.cursor;
        if self.is('-') || self.is('+') {
            self.cursor += 1;
        }
        while self.digit() || self.is('.') {
            self.cursor += 1;
        }
        let raw = self.text(start, self.cursor);
        let digits = raw.trim_start_matches(['-', '+']);
        let valid = raw.len() - digits.len() <= 1
            && match digits.split_once('.') {
                Some((a, b)) => !a.is_empty() && !b.is_empty() && !b.contains('.'),
                None => !digits.is_empty(),
            };
        self.rule(valid, || format!("Not a valid number: \"#{raw}\""))
    }
    fn term(&mut self) -> Step {
        let start = self.cursor;
        while !self.is('|') {
            self.rule(self.peek().is_some(), || {
                "Unterminated term (no closing \"|\")".into()
            })?;
            self.rule(self.cursor - start < MAX_TERM_LENGTH, || {
                format!("Term too long (more than {MAX_TERM_LENGTH} characters)")
            })?;
            self.cursor += 1;
        }
        Ok(())
    }
    fn string_constant(&mut self) -> Step {
        self.fixed('"')?;
        let mut length = 0;
        while !self.is('"') && self.peek().is_some() {
            if length > MAX_TERM_LENGTH {
                return Err(format!(
                    "Constant too long (>{MAX_TERM_LENGTH} chars) at character {}",
                    self.cursor
                ));
            }
            if self.is('\\')
                && matches!(self.source.get(self.cursor + 1), Some(&u) if u == b'"' as u16 || u == b'\\' as u16)
            {
                self.cursor += 1;
            }
            self.cursor += 1;
            length += 1;
        }
        if self.peek().is_none() {
            return Err(format!(
                "Unterminated Constant at character {}",
                self.cursor
            ));
        }
        self.rule(length > 0, || "A string value can't be empty".into())?;
        self.fixed('"')
    }
}

/// FHIRsmith's parse error for `input`, or None when its parser takes it.
pub(crate) fn fhirsmith_grammar_error(input: &str) -> Option<String> {
    let mut cursor = Cursor {
        source: input.encode_utf16().collect(),
        cursor: 0,
        depth: 0,
        concepts: 0,
    };
    cursor.parse().err()
}

#[cfg(test)]
mod tests {
    use super::fhirsmith_grammar_error as error;

    #[test]
    fn grammar_errors_are_worded_as_fhirsmith_words_them() {
        assert_eq!(
            error("367430006:{405813007=85562004:272741003=24028007}").as_deref(),
            Some(
                "A refined or conjoined attribute value must be enclosed in brackets, e.g. 405813007=(85562004:272741003=24028007) (in \"367430006:{405813007=85562004:272741003=24028007}\") at character 30"
            )
        );
        assert_eq!(
            error("abc").as_deref(),
            Some("Concept not found (next char = \"a\", in \"abc\") at character 1")
        );
        assert_eq!(
            error("123:").as_deref(),
            Some("Concept not found (next char = \"[n/a: overrun]\", in \"123:\") at character 5")
        );
        assert_eq!(
            error("123:456=789}").as_deref(),
            Some("Found content (\"}\") after end of expression at character 12")
        );
        assert_eq!(
            error("123:{456=789").as_deref(),
            Some("Expected character \"}\" but found [n/a: overrun] at character 13")
        );
        assert_eq!(
            error("123:456=#1.").as_deref(),
            Some("Not a valid number: \"#1.\" at character 12")
        );
        assert_eq!(
            error("123 |term").as_deref(),
            Some("Unterminated term (no closing \"|\") at character 10")
        );
        assert_eq!(error("123:{456=789},{1=2}"), None);
        assert_eq!(error("123:456=(789:1=2)"), None);
    }
}
