//! Reads the properties of a resource that identify it, without building a tree.
//!
//! Packages hold thousands of resources, and most are never used.

use crate::convert::{Expected, Object};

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

/// The text with nothing in the array that the root object has under this name, and everything else where it was, by line and column.
///
/// Only if the text is JSON to the letter, so that what was left out can be read later without an error, if nothing in the array has
/// a property with the name `never` or one that is written with an escape, and if what is in the array is fit to be left out.
pub fn without_array(data: &[u8], name: &str, never: &str, is_fit: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    let mut s = Scanner { data, at: if data.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 } };
    let mut array = None;
    s.space();
    s.take(b"{")?;
    loop {
        s.space();
        let start = s.at + 1;
        s.strict_string()?;
        let is_it = data[start..s.at - 1] == *name.as_bytes();
        s.space();
        s.take(b":")?;
        s.space();
        let start = s.at;
        // Less deep than the parser goes at most.
        s.value(600)?;
        if is_it {
            if array.is_some() || data[start] != b'[' {
                return None;
            }
            array = Some(start + 1..s.at - 1);
        }
        s.space();
        if s.take(b"}").is_some() {
            break;
        }
        s.take(b",")?;
    }
    let array = array?;
    std::str::from_utf8(data).ok()?;
    let mut inside = Scanner { data: &data[..array.end], at: array.start };
    while let Some(b) = inside.next() {
        if b == b'"' {
            let text = inside.string()?;
            inside.space();
            if data[inside.at] == b':' && (text == never.as_bytes() || text.contains(&b'\\')) {
                return None;
            }
        }
    }
    let cut = &data[array.clone()];
    if !is_fit(cut) {
        return None;
    }
    let lines = cut.iter().filter(|b| **b == b'\n').count();
    let last = cut.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    // Columns count UTF-16 units: two for what takes four bytes, and one for any other character.
    let columns: usize = cut[last..].iter().map(|b| if *b >= 0xF0 { 2 } else { usize::from(b & 0xC0 != 0x80) }).sum();
    Some([&data[..array.start], &vec![b'\n'; lines], &vec![b' '; columns], &data[array.end..]].concat())
}

/// Whether there are only objects between the brackets of an array, and every list, object and primitive in them is where the
/// parser of the release expects one. The text is JSON to the letter.
pub fn has_only(inside: &[u8], known: Object) -> bool {
    let mut s = Scanner { data: inside, at: 0 };
    s.expect_objects(known).is_some() && s.at == inside.len()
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

    /// The objects of a list up to its end, which is not read. `None` for something else.
    fn expect_objects(&mut self, known: Object) -> Option<()> {
        loop {
            self.space();
            match self.data.get(self.at) {
                Some(b'{') => self.expect_object(known)?,
                Some(b',') => self.at += 1,
                None | Some(b']') => return Some(()),
                Some(_) => return None,
            }
        }
    }

    fn expect_object(&mut self, known: Object) -> Option<()> {
        self.take(b"{")?;
        loop {
            match self.next()? {
                b'}' => return Some(()),
                b'"' => {}
                _ => continue,
            }
            let name = std::str::from_utf8(self.string()?).ok()?;
            self.space();
            self.take(b":")?;
            self.space();
            match known.under(name) {
                Some(Expected { is_list: true, object: Some(inner) }) => {
                    self.take(b"[")?;
                    self.expect_objects(inner)?;
                    self.take(b"]")?;
                }
                Some(Expected { is_list: false, object: Some(inner) }) => self.expect_object(inner)?,
                // No list of primitives is needed so far.
                Some(Expected { is_list: false, object: None }) if !matches!(self.data.get(self.at)?, b'[' | b'{') => self.value(0)?,
                Some(_) => return None,
                None => self.value(0)?,
            }
        }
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
            while let Some(chunk) = self.data.get(self.at..).and_then(<[u8]>::first_chunk) {
                let plain = plain_bytes(*chunk);
                self.at += plain;
                if plain < 8 {
                    break;
                }
            }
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

/// How many of these come before the first quote or backslash.
fn plain_bytes(chunk: [u8; 8]) -> usize {
    const ONES: u64 = u64::from_le_bytes([1; 8]);
    let word = u64::from_le_bytes(chunk);
    // The high bit of each zero byte. Bytes after the first one can be wrong.
    let zero = |w: u64| w.wrapping_sub(ONES) & !w & (ONES << 7);
    (zero(word ^ (ONES * b'"' as u64)) | zero(word ^ (ONES * b'\\' as u64))).trailing_zeros() as usize / 8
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
fn leaves_an_array_out() {
    let read = |data: &[u8]| crate::json::parse(std::str::from_utf8(data).unwrap()).unwrap();
    for (inside, after) in [("", ""), (r#"{"a":"]é𝄞","n":[1,{"concept":[]}]}, 2"#, r#" , "z":{"b":1}"#), ("\n {\"a\":\r\n1}\n  ,\"é𝄞\"", " ,\n\"y\":[2]")] {
        let text = format!("{{\"a\":{{\"concept\":[7]}}, \"concept\" : [{inside}]{after}}}");
        let (mut whole, rest) = (read(text.as_bytes()), read(&without_array(text.as_bytes(), "concept", "never", |_| true).unwrap()));
        let crate::json::Kind::Object(o) = &mut whole.kind else { panic!() };
        let array = &mut o.props.iter_mut().find(|p| p.name == "concept").unwrap().value;
        let crate::json::Kind::Array(a) = &mut array.kind else { panic!() };
        (a.items.clear(), a.unquoted.clear());
        assert_eq!(whole, rest, "{text}");
    }
    for no in [r#"{"a":[]}"#, r#"{"concept":{}}"#, r#"{"concept":[],"concept":[]}"#, r#"{"concept":[1,]}"#, r#"{"concept":[{"never":1}]}"#, r#"{"concept":[{"\u0061":1}]}"#, r#"{"concept":[]"#] {
        assert_eq!(without_array(no.as_bytes(), "concept", "never", |_| true), None, "{no}");
    }
    assert!(without_array(br#"{"concept":["never", "\n"]}"#, "concept", "never", |_| true).is_some());
    let deep = format!("{{\"concept\":[{}{}]}}", "[".repeat(450), "]".repeat(450));
    assert!(without_array(deep.as_bytes(), "concept", "never", |_| true).is_none());
}

#[test]
fn concepts_with_something_in_the_wrong_place_are_not_left_out() {
    use crate::convert::{keep_known, Release};
    let concept = Object::of("CodeSystem", Release::R4).unwrap().under("concept").unwrap().object.unwrap();
    let good = [
        "", r#"{"code":"a","_code":{"id":"x"},"later":{"a":[[]]}} , {"concept" : [ {"code":1} ]}"#,
        r#"{"designation":[{"use":{"code":"{"},"value":"["}],"property":[{"valueCoding":{"code":"a"}}, {"valueString":null}],"extension":[]}"#,
    ];
    let odd = [
        r#"{"designation":{}}"#, r#"{"designation":[{"use":[{}]}]}"#, r#"{"code":{}}"#, r#"{"concept":[1]}"#, r#"{"concept":["a"]}"#, "1", "[]",
        r#"{"code":"a","_code":"a"}"#, r#"{"extension":{"url":"a"}}"#, r#"{"concept":[{"concept":[{"property":[{"valueCoding":"a"}]}]}]}"#,
    ];
    let is_misshapen = |inside: &str| {
        let whole = format!(r#"{{"resourceType":"CodeSystem","concept":[{inside}]}}"#);
        keep_known(&mut crate::json::parse(&whole).unwrap(), Release::R4).is_misshapen
    };
    for (all, is_good) in [(&good[..], true), (&odd[..], false)] {
        for inside in all {
            assert_eq!((has_only(inside.as_bytes(), concept), is_misshapen(inside)), (is_good, !is_good), "{inside}");
        }
    }
    // Neither is wrong, but the one is changed and the other rare.
    for inside in [r#"{"code":["a"]}"#, "null"] {
        assert_eq!((has_only(inside.as_bytes(), concept), is_misshapen(inside)), (false, false), "{inside}");
    }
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

#[test]
fn strings_end_at_the_first_quote() {
    // Up to three special bytes among others, at all places of two words.
    let one_by_one = |data: &[u8]| {
        let mut at = 0;
        loop {
            match data.get(at)? {
                b'\\' => at += 2,
                b'"' => return Some(at),
                _ => at += 1,
            }
        }
    };
    for length in 0..20 {
        for (a, b, c) in (0..8000).map(|i| (i % 20, i / 20 % 20, i / 400)) {
            for [x, y, z] in [*b"\"\\\"", *b"\\\\\"", *b"\\\"\"", [b'"' + 1, 0xDC, b'"'], [0xA2, b'\\' + 1, b'"']] {
                let mut data = vec![b'a'; length];
                for (at, byte) in [(a, x), (b, y), (c, z)] {
                    data.get_mut(at).map(|d| *d = byte).unwrap_or_default();
                }
                let mut s = Scanner { data: &data, at: 0 };
                let found = s.string().map(<[u8]>::len);
                assert_eq!(found, one_by_one(&data), "{data:?}");
                assert!(found.is_none_or(|f| s.at == f + 1));
            }
        }
    }
}
