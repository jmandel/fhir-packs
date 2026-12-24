//! Reads the properties of a resource that identify it, without building a tree.
//!
//! Packages hold thousands of resources, and most are never used.

/// The first primitive value of each named property of the root object. Empty if this is not a JSON
/// object. Of objects and arrays with a name in `nested` it gives the text.
pub fn root_properties<'n>(data: &[u8], names: &[&'n str], nested: &[&'n str]) -> Vec<(&'n str, String)> {
    let mut found = Vec::new();
    let mut s = Scanner { data, at: 0 };
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        s.at = 3;
    }
    if s.next() != Some(b'{') {
        return found;
    }
    loop {
        match s.next() {
            Some(b'"') => {}
            Some(b',') => continue,
            _ => return found,
        }
        let Some(key) = s.string() else { return found };
        if s.next() != Some(b':') {
            return found;
        }
        let name = names.iter().find(|n| n.as_bytes() == key);
        let start = s.next();
        match start {
            Some(b'"') => {
                let Some(value) = s.string() else { return found };
                if let Some(name) = name.filter(|n| !found.iter().any(|(f, _)| f == *n)) {
                    found.push((*name, text(value)));
                }
            }
            Some(b'{' | b'[') => {
                let from = s.at - 1;
                if !s.skip_nested() {
                    return found;
                }
                if let Some(name) = nested.iter().find(|n| n.as_bytes() == key) {
                    found.push((*name, String::from_utf8_lossy(&data[from..s.at]).into_owned()));
                }
            }
            Some(_) => {
                let from = s.at - 1;
                while s.at < data.len() && !b",}] \t\r\n".contains(&data[s.at]) {
                    s.at += 1;
                }
                let value = &data[from..s.at];
                if let Some(name) = name.filter(|_| value != b"null") {
                    found.push((*name, crate::utf8::decode(value).into_owned()));
                }
            }
            None => return found,
        }
    }
}

/// Whether the object at the beginning is JSON to the letter. What follows it does not matter. Java leaves files where it is not
/// out of the list that it makes of a package.
pub fn has_object(data: &[u8]) -> bool {
    let mut s = Scanner { data, at: if data.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 } };
    s.space();
    s.data.get(s.at) == Some(&b'{') && s.value(0).is_some() && std::str::from_utf8(&data[..s.at]).is_ok()
}

struct Scanner<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    fn space(&mut self) {
        while matches!(self.data.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn take(&mut self, wanted: &[u8]) -> Option<()> {
        self.data[self.at..].starts_with(wanted).then(|| self.at += wanted.len())
    }

    /// Reads a value that is JSON to the letter. `None` if it is not.
    fn value(&mut self, depth: usize) -> Option<()> {
        // As deep as Java's library goes.
        if depth >= 1000 {
            return None;
        }
        self.space();
        match self.data.get(self.at)? {
            b'"' => self.strict_string(),
            b't' => self.take(b"true"),
            b'f' => self.take(b"false"),
            b'n' => self.take(b"null"),
            open @ (b'{' | b'[') => {
                let is_object = *open == b'{';
                let close: &[u8] = if is_object { b"}" } else { b"]" };
                self.at += 1;
                self.space();
                if self.take(close).is_some() {
                    return Some(());
                }
                loop {
                    if is_object {
                        self.space();
                        self.strict_string()?;
                        self.space();
                        self.take(b":")?;
                    }
                    self.value(depth + 1)?;
                    self.space();
                    if self.take(close).is_some() {
                        return Some(());
                    }
                    self.take(b",")?;
                }
            }
            _ => self.number(),
        }
    }

    fn strict_string(&mut self) -> Option<()> {
        self.take(b"\"")?;
        loop {
            let b = *self.data.get(self.at)?;
            self.at += 1;
            match b {
                b'"' => return Some(()),
                b'\\' => match *self.data.get(self.at)? {
                    b'u' => {
                        self.data.get(self.at + 1..self.at + 5).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
                        self.at += 5;
                    }
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.at += 1,
                    _ => return None,
                },
                0..0x20 => return None,
                _ => {}
            }
        }
    }

    fn number(&mut self) -> Option<()> {
        let digits = |s: &mut Self| {
            let start = s.at;
            while s.data.get(s.at).is_some_and(u8::is_ascii_digit) {
                s.at += 1;
            }
            (s.at > start).then_some(s.at - start)
        };
        let _ = self.take(b"-");
        let has_zero = self.data.get(self.at) == Some(&b'0');
        digits(self).filter(|n| !has_zero || *n == 1)?;
        if self.take(b".").is_some() {
            digits(self)?;
        }
        if self.take(b"e").or_else(|| self.take(b"E")).is_some() {
            let _ = self.take(b"+").or_else(|| self.take(b"-"));
            digits(self)?;
        }
        Some(())
    }

    /// The next byte that is not white space.
    fn next(&mut self) -> Option<u8> {
        loop {
            let b = *self.data.get(self.at)?;
            self.at += 1;
            if !b.is_ascii_whitespace() {
                return Some(b);
            }
        }
    }

    /// The raw content of a string whose opening quote has been read.
    fn string(&mut self) -> Option<&'a [u8]> {
        let start = self.at;
        loop {
            match *self.data.get(self.at)? {
                b'\\' => self.at += 2,
                b'"' => {
                    self.at += 1;
                    return Some(&self.data[start..self.at - 1]);
                }
                _ => self.at += 1,
            }
        }
    }

    /// Skips the rest of an object or array whose opening bracket has been read.
    fn skip_nested(&mut self) -> bool {
        let mut depth = 1;
        while depth > 0 {
            let Some(b) = self.data.get(self.at) else { return false };
            self.at += 1;
            match b {
                b'"' => {
                    if self.string().is_none() {
                        return false;
                    }
                }
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth -= 1,
                _ => {}
            }
        }
        true
    }
}

fn text(raw: &[u8]) -> String {
    let text = crate::utf8::decode(raw);
    if !text.contains('\\') {
        return text.into_owned();
    }
    let quoted = crate::json::parse(&format!("{{\"v\":\"{text}\"}}"));
    quoted.ok().and_then(|n| n.str_at("v").map(str::to_string)).unwrap_or_else(|| text.into_owned())
}

#[test]
fn finds_root_values_only() {
    let json = br#" {"contained":[{"url":"no","x":"]}\""}], "url" : "a\/b","n":4.5,"type":null,"id":"i"} "#;
    let found = root_properties(json, &["url", "id", "type", "n"], &[]);
    assert_eq!(found, [("url", "a/b".into()), ("n", "4.5".into()), ("id", "i".into())]);
    assert!(root_properties(b"[1]", &["url"], &[]).is_empty());
    let nested = root_properties(json, &["id"], &["contained", "id"]);
    assert_eq!(nested, [("contained", r#"[{"url":"no","x":"]}\""}]"#.into()), ("id", "i".into())]);
}

#[test]
fn tells_json_from_what_is_nearly_json() {
    for good in [r#" {"a":[1,-0.5e+3,{},[],"\u00e9\n",true,null]} x"#, "\u{FEFF}{}"] {
        assert!(has_object(good.as_bytes()), "{good}");
    }
    for bad in [r#"{"a":1,}"#, "{'a':1}", r#"{"a":[1,,2]}"#, r#"{"a":01}"#, r#"{"a":1"#, r#"{"a":"\x"}"#, "{\"a\":\"\t\"}", r#"{"a" 1}"#, r#"{"a":nil}"#, "[]", ""] {
        assert!(!has_object(bad.as_bytes()), "{bad}");
    }
    assert!(!has_object(b"{\"a\":\"\xff\"}"));
}
