//! A stored JSON text rewritten as `serde_json` would write the value it parses to, without
//! building the value: a search that lists a stored code system of hundreds of KB sends its
//! text, not a tree parsed and serialized again (`View::listed_hit_text`).

/// `text` as `serde_json::to_string` writes `serde_json::from_str::<Value>(text)` with its
/// top-level `id` set to `id` (in place, or last when it has none), or None when it can not
/// tell that it would: the text is not an object, has a property twice in an object, or is
/// not JSON. Strings without escapes and plain integers are copied; the others are read and
/// written by `serde_json` one at a time.
pub(crate) fn compact_with_id(text: &str, id: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = skip_space(bytes, 0);
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    let mut writer = Writer {
        text,
        out: &mut out,
        id,
        depth: 0,
    };
    at = writer.object(at, true)?;
    (skip_space(bytes, at) == bytes.len()).then_some(out)
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r') {
        at += 1;
    }
    at
}

struct Writer<'a> {
    text: &'a str,
    out: &'a mut String,
    id: &'a str,
    depth: usize,
}

/// The names of an object so far: compared one by one while there are few, hashed after.
#[derive(Default)]
struct Names<'a> {
    few: Vec<std::borrow::Cow<'a, str>>,
    many: Option<std::collections::HashSet<std::borrow::Cow<'a, str>>>,
}
impl<'a> Names<'a> {
    /// false when the object has the name already
    fn insert(&mut self, name: std::borrow::Cow<'a, str>) -> bool {
        if let Some(many) = &mut self.many {
            return many.insert(name);
        }
        if self.few.contains(&name) {
            return false;
        }
        self.few.push(name);
        if self.few.len() > 8 {
            self.many = Some(self.few.drain(..).collect());
        }
        true
    }
}

impl<'a> Writer<'a> {
    fn bytes(&self) -> &'a [u8] {
        self.text.as_bytes()
    }

    /// The value at `at` (after any space); where it ends.
    fn value(&mut self, at: usize) -> Option<usize> {
        let bytes = self.bytes();
        let at = skip_space(bytes, at);
        match *bytes.get(at)? {
            b'{' => self.object(at, false),
            b'[' => self.array(at),
            b'"' => {
                let (end, _) = self.string(at)?;
                Some(end)
            }
            b't' => self.literal(at, "true"),
            b'f' => self.literal(at, "false"),
            b'n' => self.literal(at, "null"),
            b'-' | b'0'..=b'9' => self.number(at),
            _ => None,
        }
    }

    fn literal(&mut self, at: usize, word: &str) -> Option<usize> {
        self.text[at..].starts_with(word).then(|| {
            self.out.push_str(word);
            at + word.len()
        })
    }

    fn number(&mut self, at: usize) -> Option<usize> {
        let bytes = self.bytes();
        let mut end = at;
        while end < bytes.len()
            && matches!(bytes[end], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        {
            end += 1;
        }
        let token = &self.text[at..end];
        let digits = token.strip_prefix('-').unwrap_or(token);
        // (a plain integer as serde_json keeps it: not `-0`, which it reads as 0)
        let plain = !digits.is_empty()
            && digits.len() <= 18
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'))
            && token != "-0";
        if plain {
            self.out.push_str(token);
        } else {
            let number: serde_json::Number = serde_json::from_str(token).ok()?;
            self.out.push_str(&number.to_string());
        }
        Some(end)
    }

    /// The string at `at` written out; where it ends, and the text it names.
    fn string(&mut self, at: usize) -> Option<(usize, std::borrow::Cow<'a, str>)> {
        let bytes = self.bytes();
        let mut end = at + 1;
        let mut escaped = false;
        loop {
            match *bytes.get(end)? {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    end += 2;
                }
                0..=0x1f => return None,
                _ => end += 1,
            }
        }
        let raw = &self.text[at..=end];
        if escaped {
            let read: String = serde_json::from_str(raw).ok()?;
            self.out
                .push_str(&serde_json::to_string(&read).expect("a string is serializable"));
            Some((end + 1, read.into()))
        } else {
            self.out.push_str(raw);
            Some((end + 1, self.text[at + 1..end].into()))
        }
    }

    fn array(&mut self, at: usize) -> Option<usize> {
        self.depth += 1;
        if self.depth > crate::json_deep::MAX_DEPTH {
            return None;
        }
        let bytes = self.bytes();
        self.out.push('[');
        let mut at = skip_space(bytes, at + 1);
        if bytes.get(at) == Some(&b']') {
            self.out.push(']');
            self.depth -= 1;
            return Some(at + 1);
        }
        loop {
            at = skip_space(bytes, self.value(at)?);
            match *bytes.get(at)? {
                b',' => {
                    self.out.push(',');
                    at += 1;
                }
                b']' => {
                    self.out.push(']');
                    self.depth -= 1;
                    return Some(at + 1);
                }
                _ => return None,
            }
        }
    }

    /// An object; the outermost (`top`) has its `id` set.
    fn object(&mut self, at: usize, top: bool) -> Option<usize> {
        self.depth += 1;
        if self.depth > crate::json_deep::MAX_DEPTH {
            return None;
        }
        let bytes = self.bytes();
        let mut names = Names::default();
        let mut has_id = false;
        self.out.push('{');
        let mut at = skip_space(bytes, at + 1);
        let mut first = true;
        if bytes.get(at) != Some(&b'}') {
            loop {
                if bytes.get(at) != Some(&b'"') {
                    return None;
                }
                if !first {
                    self.out.push(',');
                }
                first = false;
                let (end, name) = self.string(at)?;
                let is_id = top && name == "id";
                if !names.insert(name) {
                    return None;
                }
                at = skip_space(bytes, end);
                if bytes.get(at) != Some(&b':') {
                    return None;
                }
                self.out.push(':');
                if is_id {
                    has_id = true;
                    // (the value is read for its end and written as the id instead)
                    let mark = self.out.len();
                    at = self.value(at + 1)?;
                    self.out.truncate(mark);
                    self.out.push_str(
                        &serde_json::to_string(self.id).expect("a string is serializable"),
                    );
                } else {
                    at = self.value(at + 1)?;
                }
                at = skip_space(bytes, at);
                match *bytes.get(at)? {
                    b',' => at = skip_space(bytes, at + 1),
                    b'}' => break,
                    _ => return None,
                }
            }
        }
        if top && !has_id {
            if !first {
                self.out.push(',');
            }
            self.out.push_str("\"id\":");
            self.out
                .push_str(&serde_json::to_string(self.id).expect("a string is serializable"));
        }
        self.out.push('}');
        self.depth -= 1;
        Some(at + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn reference(text: &str, id: &str) -> Option<String> {
        let mut value: Value = serde_json::from_str(text).ok()?;
        value.as_object()?;
        value["id"] = id.into();
        Some(value.to_string())
    }

    #[test]
    fn writes_what_serde_json_writes_of_the_parsed_value() {
        let texts = [
            r#"{"resourceType":"CodeSystem","id":"x","concept":[{"code":"a"}]}"#,
            "{\n  \"resourceType\" : \"CodeSystem\",\n  \"url\" : \"http://example.org/cs\",\n  \"concept\" : [ {\n    \"code\" : \"a\", \"display\" : \"\\u00e9t\\u00E9 \\/ \\\"q\\\" \\n\"\n  } ]\n}\n",
            r#"{"id":"same","n":[0,-1,12,1.5,1.50,1e3,-0,-0.0,123456789012345678901234,2.5E-3,18446744073709551615]}"#,
            r#"{"a":{},"b":[],"c":[[],{}],"d":null,"e":true,"f":false,"id":7}"#,
            r#"{}"#,
            r#"  {"x":"\ud83d\ude00 \u2028 tab\t"}  "#,
            r#"{"k\u0069d":1,"id\u0020":2}"#,
            r#"{"nested":{"id":"inner"},"text":"日本語 ü"}"#,
        ];
        for text in texts {
            for id in ["x", "other", "with \"quote\""] {
                assert_eq!(
                    compact_with_id(text, id),
                    reference(text, id),
                    "{text} / {id}"
                );
            }
        }
    }

    #[test]
    fn declines_what_it_can_not_tell() {
        for text in [
            r#"{"a":1,"a":2}"#,
            r#"{"id":1,"id":2}"#,
            r#"{"a":[1,2,]}"#,
            r#"[1]"#,
            r#"{"a":1} x"#,
            "{\"a\":\"raw\ncontrol\"}",
            r#"{"a":tru}"#,
            r#"{"a":"\ud800"}"#,
            r#"{"a":1"#,
        ] {
            assert_eq!(compact_with_id(text, "x"), None, "{text}");
        }
        // many names in one object are hashed: a repeat among them is found too
        let mut many: Vec<String> = (0..20).map(|i| format!("\"k{i}\":{i}")).collect();
        many.push("\"k3\":0".into());
        assert_eq!(
            compact_with_id(&format!("{{{}}}", many.join(",")), "x"),
            None
        );
    }
}
