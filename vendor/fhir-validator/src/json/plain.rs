//! A fast parser for JSON without anything unusual, which nearly all content is.
//!
//! It gives exactly the tree of the parser that is ported from Java, with its positions, or it gives up: at every fault,
//! at everything only the lenient mode allows, and where Java's positions are odd (an array in an array). Then the
//! other one reads the text from the start. So this one needs no messages, and it has nothing to decide.

use super::{Array, Kind, Loc, Names, Node, Object, Property, MAX_DEPTH};

/// `line` is added to the line of each position. With `unique`, an object may not have two properties of the same name.
pub fn parse(source: &str, line: i32, unique: bool) -> Option<Node> {
    let mut p = Parser { source, data: source.as_bytes(), at: 0, line: line + 1, line_start: 0, wide: 0, unique, props: Stack(Vec::new()), items: Stack(Vec::new()) };
    if p.data.starts_with(BOM) {
        // It counts for nothing, not even for a column.
        (p.at, p.line_start) = (3, 3);
    }
    if p.next()? != b'{' {
        return None;
    }
    let start = p.here();
    p.at += 1;
    let (object, _) = p.object(1)?;
    let end = p.here();
    p.skip_space();
    (p.at == p.data.len()).then_some(Node { kind: Kind::Object(object), start, end, comments: Vec::new() })
}

const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

struct Parser<'s> {
    source: &'s str,
    data: &'s [u8],
    at: usize,
    line: i32,
    line_start: usize,
    /// How many more bytes than UTF-16 units there are before `at` in this line.
    wide: usize,
    unique: bool,
    /// The properties and items so far of all that is open.
    props: Stack<Property>,
    items: Stack<Node>,
}

/// What belongs to all lists that are open. Each gets its own at its end, in one piece of the right size, instead of memory that
/// grows with it. One with many gets a place of its own early, so that they are never there twice.
struct Stack<T>(Vec<T>);

/// What a list on a stack has so far.
struct Open<T> {
    first: usize,
    own: Vec<T>,
}

const MANY: usize = 256;

impl<T> Stack<T> {
    fn open(&self) -> Open<T> {
        Open { first: self.0.len(), own: Vec::new() }
    }

    /// It is all on the stack, or all in a place of its own.
    fn of<'a>(&'a self, list: &'a Open<T>) -> &'a [T] {
        if list.own.is_empty() { &self.0[list.first..] } else { &list.own }
    }

    fn push(&mut self, list: &mut Open<T>, item: T) {
        if list.own.is_empty() && self.0.len() - list.first < MANY {
            return self.0.push(item);
        }
        list.own.extend(self.0.drain(list.first..));
        list.own.push(item);
    }

    fn close(&mut self, mut list: Open<T>) -> Vec<T> {
        if list.own.is_empty() {
            return self.0.drain(list.first..).collect();
        }
        list.own.shrink_to_fit();
        list.own
    }
}

/// For each byte, whether it belongs to a string without further thought.
static PLAIN: [bool; 256] = {
    let mut plain = [false; 256];
    let mut b = 0x20;
    while b < 0x80 {
        plain[b] = b != b'"' as usize && b != b'\\' as usize;
        b += 1;
    }
    plain
};

/// Whether all eight bytes are plain. It may say no although they are.
fn all_plain(chunk: [u8; 8]) -> bool {
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    const HIGH: u64 = ONES << 7;
    let word = u64::from_ne_bytes(chunk);
    let zero = |w: u64| w.wrapping_sub(ONES) & !w;
    let quote = zero(word ^ (ONES * b'"' as u64));
    let escape = zero(word ^ (ONES * b'\\' as u64));
    let control = word.wrapping_sub(ONES * 0x20);
    (quote | escape | control | word) & HIGH == 0
}

impl Parser<'_> {
    /// The position of the next byte.
    fn here(&self) -> Loc {
        Loc { line: self.line, col: (self.at - self.line_start - self.wide) as i32 + 1 }
    }

    /// Counts a line break that has just been passed.
    fn new_line(&mut self) {
        self.line += 1;
        (self.line_start, self.wide) = (self.at, 0);
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.data.get(self.at) {
            match b {
                b' ' | b'\r' | b'\t' => self.at += 1,
                b'\n' => {
                    self.at += 1;
                    self.new_line();
                }
                _ => return,
            }
        }
    }

    /// The next byte that is not white space, without passing it.
    fn next(&mut self) -> Option<u8> {
        self.skip_space();
        self.data.get(self.at).copied()
    }

    /// The rest of an object whose bracket has been passed, and the position that Java gives for its end.
    fn object(&mut self, depth: usize) -> Option<(Object, Loc)> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let opened = self.here();
        let (mut props, mut names) = (self.props.open(), Names::default());
        if self.next()? == b'}' {
            self.at += 1;
            return Some((Object::default(), opened));
        }
        loop {
            if self.next()? != b'"' {
                return None;
            }
            self.at += 1;
            let name = self.string()?;
            if self.unique && names.have(&name, self.props.of(&props)) {
                return None;
            }
            if self.next()? != b':' {
                return None;
            }
            self.at += 1;
            let value = self.value(depth, false)?;
            self.props.push(&mut props, Property { name, value, no_comma: false, unquoted_name: false, unquoted_value: false });
            let after = self.next()?;
            self.at += 1;
            match after {
                b',' => {}
                b'}' => return Some((Object { props: self.props.close(props), extra_comma: false }, self.here())),
                _ => return None,
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Array> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let mut items = self.items.open();
        if self.next()? == b']' {
            self.at += 1;
            return Some(Array::default());
        }
        loop {
            let item = self.value(depth, true)?;
            self.items.push(&mut items, item);
            let after = self.next()?;
            self.at += 1;
            match after {
                b',' => {}
                b']' => {
                    let items = self.items.close(items);
                    let unquoted = vec![false; items.len()];
                    return Some(Array { items, unquoted, extra_comma: false });
                }
                _ => return None,
            }
        }
    }

    fn value(&mut self, depth: usize, in_array: bool) -> Option<Node> {
        // The strict way is for definitions, which are also read for others, and in statics.
        if !self.unique {
            crate::budget::look();
        }
        let first = self.next()?;
        let start = self.here();
        let from = self.at;
        self.at += 1;
        let kind = match first {
            b'"' => Kind::String(self.string()?),
            b'{' => {
                let (object, end) = self.object(depth + 1)?;
                return Some(Node { kind: Kind::Object(object), start, end, comments: Vec::new() });
            }
            b'[' if !in_array => Kind::Array(self.array(depth + 1)?),
            b'-' | b'0'..=b'9' => {
                self.pass(|b| b.is_ascii_digit() || b"-.+eE".contains(&b));
                Kind::Number(self.source[from..self.at].to_string())
            }
            b't' | b'f' | b'n' => {
                self.pass(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
                match &self.data[from..self.at] {
                    b"true" => Kind::Boolean(true),
                    b"false" => Kind::Boolean(false),
                    b"null" => Kind::Null,
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(Node { kind, start, end: self.here(), comments: Vec::new() })
    }

    fn pass(&mut self, accept: impl Fn(u8) -> bool) {
        while self.data.get(self.at).is_some_and(|b| accept(*b)) {
            self.at += 1;
        }
    }

    /// The rest of a string whose first quote has been passed.
    fn string(&mut self) -> Option<String> {
        let mut text = String::new();
        let mut from = self.at;
        loop {
            while let Some(chunk) = self.data.get(self.at..self.at + 8) {
                if !all_plain(chunk.try_into().expect("eight bytes")) {
                    break;
                }
                self.at += 8;
            }
            while PLAIN[usize::from(*self.data.get(self.at)?)] {
                self.at += 1;
            }
            match self.data[self.at] {
                b'"' => {
                    let rest = &self.source[from..self.at];
                    self.at += 1;
                    if text.is_empty() {
                        return Some(rest.to_string());
                    }
                    text.push_str(rest);
                    return Some(text);
                }
                b'\\' => {
                    text.push_str(&self.source[from..self.at]);
                    text.push(self.escape()?);
                    from = self.at;
                }
                b'\n' => {
                    self.at += 1;
                    self.new_line();
                }
                b'\t' | b'\r' => self.at += 1,
                0..0x80 => return None,
                // Java leaves these out, wherever they are.
                0xEF if self.data[self.at..].starts_with(BOM) => return None,
                0..0xE0 => {
                    self.at += 2;
                    self.wide += 1;
                }
                // Three bytes are one unit, and four are two.
                0..0xF0 => {
                    self.at += 3;
                    self.wide += 2;
                }
                _ => {
                    self.at += 4;
                    self.wide += 2;
                }
            }
        }
    }

    fn escape(&mut self) -> Option<char> {
        let code = *self.data.get(self.at + 1)?;
        self.at += 2;
        Some(match code {
            b'"' | b'\'' | b'\\' | b'/' => char::from(code),
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.unit()?;
                if !(0xD800..0xE000).contains(&first) {
                    return char::from_u32(first);
                }
                // The two halves of a pair have to stand together.
                if first >= 0xDC00 || !self.data[self.at..].starts_with(b"\\u") {
                    return None;
                }
                self.at += 2;
                let second = self.unit().filter(|u| (0xDC00..0xE000).contains(u))?;
                return char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00));
            }
            _ => return None,
        })
    }

    fn unit(&mut self) -> Option<u32> {
        let digits = self.data.get(self.at..self.at + 4)?;
        self.at += 4;
        digits.iter().try_fold(0, |n, d| Some(n << 4 | char::from(*d).to_digit(16)?))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Parser as Slow;
    use super::*;

    /// Compares with the parser that was ported. Says whether this one gave up.
    fn compare(text: &str) -> bool {
        let (strict, lenient) = (parse(text, 0, true), parse(text, 7, false));
        if let Some(node) = &strict {
            assert_eq!(Slow::new(text, false, 0).unwrap().element().as_ref(), Ok(node), "{text}");
            let mut content = Slow::new(text, false, 0).unwrap();
            content.misreads = true;
            assert_eq!(content.object_source().as_ref(), Ok(node), "{text}");
        }
        if let Some(node) = &lenient {
            assert_eq!(Slow::new(text, true, 7).unwrap().object_source().as_ref(), Ok(node), "{text}");
        }
        assert!(strict.is_none() || lenient.is_some());
        lenient.is_none()
    }

    #[test]
    fn reads_what_is_usual() {
        for text in [
            r#"{}"#,
            " \r\n\t{ \n} \n",
            "\u{FEFF}{\"a\" : 1}",
            r#"{"a":[],"b":{},"c":[{}, {"d":[]}],"e":[1,"x",true,null,-1.50E+3]}"#,
            "{\n  \"a\": {\n    \"b\": [ \"c\" ,\n 2 ]\n  } ,\n\"é𝄞\" : \"x𝄞y\", \"z\":\"é\"}",
            r#"{"a":"\"\\\/\n\r\t\u00e9\ud834\udd1e\u0000 long enough for eight","b":"é\n"}"#,
            "{\"a\":\"two\nlines\tand a tab\", \"b\":0}",
            r#"{"a":1-2.}"#,
            r#"{"a":123456789012345678901234567890.12345678901234567890123456789012345678901234567890e-400}"#,
        ] {
            assert!(!compare(text), "{text}");
        }
    }

    /// The deepest content that is allowed.
    #[test]
    fn counts_levels_alike() {
        let nested = |n: usize, open: &str, close: &str| open.repeat(n) + "1" + &close.repeat(n);
        for n in 495..505 {
            compare(&nested(n, "{\"a\":", "}"));
            compare(&nested(n / 2, "{\"a\":[", "]}"));
        }
        assert!(!compare(&nested(499, "{\"a\":", "}")));
    }

    #[test]
    fn leaves_the_rest() {
        let deep = "{\"a\":".repeat(500) + "1" + &"}".repeat(500);
        for text in [
            "", "[]", "1", "{", "{\"a\"", "{\"a\":1", "{\"a\":1}x", "{\"a\":1,}", "{\"a\":[1,]}", "{a:1}", "{\"a\":b}", "{\"a\":1 \"b\":2}",
            "{//x\n}", "{\"a\":\"\\b\"}", "{\"a\":\"\\u+123\"}", "{\"a\":\"\\ud834\"}", "{\"a\":\"\\udd1e\"}", "{\"a\":\"\\ud834x\"}", "{\"a\":\"\u{0}\"}",
            "{\"a\":\"\u{FEFF}\"}", "{\"a\":[[1]]}", "{\"a\":[[]]}", "{\"a\":\"x", "{\"a\":nul}", "{\"a\":\"\\u12", &deep,
        ] {
            assert!(compare(text), "{text}");
        }
        assert!(parse(r#"{"a":1,"a":2}"#, 0, true).is_none());
        assert!(!compare(r#"{"a":1,"a":2}"#));
    }

    /// Changes good content in many ways: whatever comes out, both agree on it or this one gives up.
    #[test]
    fn agrees_about_damaged_content() {
        let good = "{\"a\":[{\"b\":\"x\\n𝄞\\u00e9\", \"c\":-1.5},\r\n {}, true],\n \"é\":{\"d\":null,\"e\":[]},\"f\":\"long string here\"}";
        let parts: Vec<char> = good.chars().collect();
        let other: Vec<char> = "{}[]\":,\\ \n\t/u0dtne-é𝄞\u{FEFF}x".chars().collect();
        let mut read = 0;
        for i in 0..parts.len() {
            for c in &other {
                let mut inserted = parts.clone();
                inserted.insert(i, *c);
                read += usize::from(!compare(&inserted.iter().collect::<String>()));
                let mut replaced = parts.clone();
                replaced[i] = *c;
                read += usize::from(!compare(&replaced.iter().collect::<String>()));
            }
            for j in i..parts.len().min(i + 12) {
                let cut: String = parts[..i].iter().chain(&parts[j..]).collect();
                read += usize::from(!compare(&cut));
            }
        }
        assert!(read > 500, "{read}");
    }

    /// Numbers that look random and are always the same.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % n
        }

        fn pick(&mut self, all: &[&str]) -> String {
            all[self.below(all.len())].to_string()
        }

        fn space(&mut self) -> String {
            self.pick(&["", "", "", " ", "\n", "\r\n  ", "\t", " \n\n "])
        }

        fn string(&mut self) -> String {
            const PARTS: [&str; 20] = [
                "a", "é", "€", "𝄞", " ", "\\n", "\\\"", "\\\\", "\\/", "\\'", "\\u00e9", "\\uD834\\uDD1E", "\\u0000", "\\uFEFF", "\n", "\t", "{[:,]}", "//",
                "eight or more plain letters", "\u{7f}\u{80}\u{7ff}\u{800}\u{ffff}\u{10ffff}",
            ];
            format!("\"{}\"", (0..self.below(5)).map(|_| self.pick(&PARTS)).collect::<String>())
        }

        fn value(&mut self, depth: usize) -> String {
            let count = if depth > 4 { 0 } else { self.below(5) };
            match self.below(8) {
                0..=2 => {
                    let one = |r: &mut Self| [r.space(), r.string(), r.space(), ":".into(), r.space(), r.value(depth + 1), r.space()].concat();
                    let all: Vec<String> = (0..count).map(|_| one(self)).collect();
                    format!("{{{}{}}}", self.space(), all.join(","))
                }
                3 | 4 => {
                    let all: Vec<String> = (0..count).map(|_| [self.space(), self.value(depth + 1), self.space()].concat()).collect();
                    format!("[{}{}]", self.space(), all.join(","))
                }
                5 => self.string(),
                6 => self.pick(&["0", "-0.0", "1.50", "1e999", "-1.2E-3", "123456789012345678901234567890.10", "00", "-", "1.2.3", "+1"]),
                _ => self.pick(&["true", "false", "null", "True", "nul"]),
            }
        }

        /// Takes something out, puts something in, or exchanges it.
        fn damage(&mut self, text: &str) -> String {
            let mut chars: Vec<char> = text.chars().collect();
            for _ in 0..1 + self.below(3) {
                let from = self.below(chars.len() + 1);
                let to = (from + self.below(4)).min(chars.len());
                let new = self.pick(&["", "", "{", "}", "[", "]", "\"", ":", ",", "\\", "\\u", "\\ud834", "/", "//x\n", "/*", "\u{FEFF}", "\u{0}", "\n", "x", "1", "-", "é", "𝄞"]);
                chars.splice(from..to, new.chars());
            }
            chars.into_iter().collect()
        }
    }

    #[test]
    fn agrees_about_random_content() {
        let mut r = Random(1);
        let (mut good, mut damaged) = (0, 0);
        for _ in 0..20_000 {
            let object = [r.space(), "{".into(), r.string(), ":".into(), r.value(0), "}".into(), r.space()].concat();
            good += usize::from(!compare(&object));
            damaged += usize::from(!compare(&r.damage(&object)));
        }
        // Enough of both is read, and not left to the other parser.
        assert!(good > 5_000 && damaged > 1_000, "{good} {damaged}");
    }

    /// With all JSON in a folder or below it, also in packages. Each file is damaged as well, which is the greater part of
    /// the work: `PACKAGES=work/packages cargo test --release -- --ignored agrees_about_files`.
    #[test]
    #[ignore]
    fn agrees_about_files() {
        use std::io::Read;
        fn list(folder: &std::path::Path, all: &mut Vec<std::path::PathBuf>) {
            for path in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
                if path.is_dir() { list(&path, all) } else { all.push(path) }
            }
        }
        let mut files = Vec::new();
        list(std::env::var("PACKAGES").expect("a folder").as_ref(), &mut files);
        let next = std::sync::Mutex::new(files.iter());
        let work = || {
            let (mut read, mut left) = (0, 0);
            let mut check = |data: &[u8]| {
                let text = String::from_utf8_lossy(data);
                let left_out = compare(&text);
                // Large files say nothing new, and copying them takes long.
                if text.len() < 1 << 20 {
                    compare(&Random(text.len() as u64).damage(&text));
                }
                (read, left) = (read + 1, left + usize::from(left_out));
            };
            loop {
                let Some(file) = next.lock().unwrap().next() else { return (read, left) };
                if file.extension().is_some_and(|e| e == "json") {
                    check(&std::fs::read(file).unwrap());
                } else if file.extension().is_some_and(|e| e == "tgz") {
                    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(file).unwrap()));
                    for mut entry in archive.entries().unwrap().flatten() {
                        if entry.path().is_ok_and(|p| p.extension().is_some_and(|e| e == "json")) {
                            let mut data = Vec::new();
                            entry.read_to_end(&mut data).unwrap();
                            check(&data);
                        }
                    }
                }
            }
        };
        let counts: Vec<(usize, usize)> = std::thread::scope(|s| {
            let spawn = |_| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).unwrap();
            let all: Vec<_> = (0..4).map(spawn).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let (read, left) = counts.into_iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        println!("{read} files, of which the fast parser left {left} to the other");
    }
}
