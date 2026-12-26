//! Reads DER and what of BER Java takes in its place, as far as certificates need it. Errors are those of Java, without the
//! package of the exception.

use std::rc::Rc;

type Result<T> = std::result::Result<T, String>;

fn io<T>(text: impl std::fmt::Display) -> Result<T> {
    Err(format!("IOException: {text}"))
}

/// A tag with its content, and where that is in the bytes that it was read from.
#[derive(Debug, Clone)]
pub struct Value { pub tag: u8, buffer: Rc<[u8]>, start: usize, end: usize }

/// Values one after another. Positions in errors count from the start of the buffer.
#[derive(Clone)]
pub struct Reader { buffer: Rc<[u8]>, at: usize, end: usize }

impl Reader {
    pub fn new(source: &[u8]) -> Reader {
        Reader { buffer: source.into(), at: 0, end: source.len() }
    }

    /// How many bytes are left. Below zero if Java went on too far, see `next`.
    pub fn left(&self) -> isize {
        self.end as isize - self.at as isize
    }

    /// All that is left.
    pub fn rest(&self) -> &[u8] {
        self.buffer.get(self.at..self.end).unwrap_or_default()
    }

    pub fn next(&mut self) -> Result<Value> {
        let [tag, first, rest @ ..] = self.rest() else { return io("Too short") };
        let (tag, first) = (*tag, *first);
        if tag & 0x1f == 0x1f {
            return io(format!("Tag number over 30 at {} is not supported", self.at));
        }
        if first == 0x80 {
            if tag & 0x20 == 0 {
                return io("Indefinite length encoding not supported with non-constructed data");
            }
            // The value is read from a copy in which it has a length. After it, Java goes on too far, by as many bytes as the
            // buffer has after the end of this reader.
            let (content, used) = with_lengths(rest)?;
            let value = Value::only(&write(tag, &content))?;
            self.at += 2 + used + (self.buffer.len() - self.end);
            return Ok(value);
        }
        let (count, length) = match first {
            0..=0x7f => (0, usize::from(first)),
            0x81..=0x84 => {
                let count = usize::from(first & 0x7f);
                let Some(bytes) = rest.get(..count) else { return io("Not enough length bytes") };
                (count, bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
            }
            _ => return io("Invalid lenByte"),
        };
        if length > i32::MAX as usize {
            return io("Invalid length bytes");
        }
        if rest.len() - count < length {
            // Java's text: the Java machine, with the name of the exception.
            return Err("EOFException: not enough content".into());
        }
        let start = self.at + 2 + count;
        self.at = start + length;
        Ok(Value { tag, buffer: self.buffer.clone(), start, end: self.at })
    }

    /// All values that are left.
    pub fn all(mut self) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        while self.left() > 0 {
            all.push(self.next()?);
        }
        Ok(all)
    }

    /// The parts of the next value, which has to have this tag.
    pub fn list(&mut self, tag: u8) -> Result<Vec<Value>> {
        let value = self.next()?;
        if value.tag == tag { value.parts().all() } else { io("Not the correct tag") }
    }
}

/// The values up to the one that ends an encoding without a length, with a length for each that has none, and how many bytes they
/// are.
fn with_lengths(source: &[u8]) -> Result<(Vec<u8>, usize)> {
    const TOO_LITTLE: &str = "not enough data to resolve indef len BER";
    enum Part {
        /// A value with a length: its tag, and where its content is.
        Value(u8, usize, usize),
        /// The beginning of one without, which will be in the list of lengths.
        Begin(u8, usize),
    }
    let (mut parts, mut lengths) = (Vec::new(), vec![0]);
    // Those that are not ended.
    let mut open = vec![0];
    let mut at = 0;
    let size = |length: usize| header(0, length).len() + length;
    while let Some(inside) = open.last().copied() {
        let [tag, first, ..] = source[at..] else { return io(TOO_LITTLE) };
        at += 2;
        if (tag, first) == (0, 0) {
            open.pop();
            if let Some(outer) = open.last() {
                lengths[*outer] += size(lengths[inside]);
            }
            continue;
        }
        if first == 0x80 {
            parts.push(Part::Begin(tag, lengths.len()));
            open.push(lengths.len());
            lengths.push(0);
            continue;
        }
        let mut length = usize::from(first);
        if first > 0x80 {
            let count = usize::from(first & 0x7f);
            if count > 4 {
                return io("Too much data");
            }
            let Some(bytes) = source.get(at..at + count) else { return io(TOO_LITTLE) };
            length = bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b));
            at += count;
        }
        if source.len() - at < length {
            return io(TOO_LITTLE);
        }
        parts.push(Part::Value(tag, at, at + length));
        lengths[inside] += size(length);
        at += length;
    }
    let mut out = Vec::with_capacity(lengths[0]);
    for part in parts {
        match part {
            Part::Value(tag, start, end) => {
                out.extend(header(tag, end - start));
                out.extend(&source[start..end]);
            }
            Part::Begin(tag, i) => out.extend(header(tag, lengths[i])),
        }
    }
    Ok((out, at))
}

impl Value {
    /// The one value that a text has.
    pub fn only(source: &[u8]) -> Result<Value> {
        let mut reader = Reader::new(source);
        let value = reader.next()?;
        if reader.left() != 0 { io("extra data at the end") } else { Ok(value) }
    }

    pub fn content(&self) -> &[u8] {
        &self.buffer[self.start..self.end]
    }

    /// The value with its tag and length.
    pub fn whole(&self) -> Vec<u8> {
        write(self.tag, self.content())
    }

    pub fn parts(&self) -> Reader {
        Reader { buffer: self.buffer.clone(), at: self.start, end: self.end }
    }

    /// The parts of a sequence or a set.
    pub fn list(&self) -> Result<Reader> {
        match self.tag {
            0x30 | 0x31 => Ok(self.parts()),
            tag => io(format!("toDerInputStream rejects tag type {}", tag as i8)),
        }
    }

    /// Whether this is part `n` of something with parts by number, and has parts itself or not.
    pub fn is_choice(&self, n: u8, has_parts: bool) -> bool {
        self.tag == 0x80 | n | if has_parts { 0x20 } else { 0 }
    }

    fn check_tag(&self, tag: u8, method: &str, text: &str) -> Result<()> {
        if self.tag == tag { Ok(()) } else { io(format!("DerValue.{method}, {text}{}", self.tag as i8)) }
    }

    /// The same content behind another tag.
    pub fn with_tag(&self, tag: u8) -> Result<Value> {
        Value::only(&write(tag, self.content()))
    }

    /// The bytes of a whole number.
    pub fn number(&self) -> Result<&[u8]> {
        self.whole_number(2)
    }

    pub fn whole_number(&self, tag: u8) -> Result<&[u8]> {
        self.check_tag(tag, "getBigIntegerInternal", "not expected ")?;
        if self.content().is_empty() { io("Invalid encoding: zero length Int value") } else { Ok(self.content()) }
    }

    /// A whole number that has to fit in 32 bits.
    pub fn small_number(&self) -> Result<i32> {
        self.small_whole_number(2)
    }

    pub fn small_whole_number(&self, tag: u8) -> Result<i32> {
        let bytes = self.whole_number(tag)?;
        let is_negative = bytes[0] & 0x80 != 0;
        let fill = if is_negative { 0xff } else { 0 };
        let kept = &bytes[bytes.iter().take_while(|b| **b == fill).count()..];
        let n = kept.iter().fold(if is_negative { -1i64 } else { 0 }, |n, b| n << 8 | i64::from(*b));
        match (kept.len() <= 4).then(|| i32::try_from(n).ok()).flatten() {
            Some(n) => Ok(n),
            None if is_negative => io("Integer below minimum valid value"),
            None => io("Integer exceeds maximum valid value"),
        }
    }

    pub fn boolean(&self) -> Result<bool> {
        self.check_tag(1, "getBoolean", "not a BOOLEAN ")?;
        match self.content() {
            [b] => Ok(*b != 0),
            other => io(format!("DerValue.getBoolean, invalid length {}", other.len())),
        }
    }

    pub fn octets(&self) -> Result<Vec<u8>> {
        // It can be in parts, and these again.
        let (mut all, mut open) = (Vec::new(), Vec::new());
        let mut value = self.clone();
        loop {
            if value.tag == 0x24 {
                open.push(value.parts());
            } else {
                value.check_tag(4, "getOctetString", "not an Octet String: ")?;
                all.extend(value.content());
            }
            while open.last().is_some_and(|parts: &Reader| parts.left() <= 0) {
                open.pop();
            }
            let Some(parts) = open.last_mut() else { return Ok(all) };
            value = parts.next()?;
        }
    }

    /// The content of a bit string. The bits that do not count are zero.
    pub fn bits(&self) -> Result<Vec<u8>> {
        Ok(self.bits_and_unused()?.0)
    }

    /// The content of a bit string, and how many of its last bits do not count.
    pub fn bits_and_unused(&self) -> Result<(Vec<u8>, u8)> {
        self.check_tag(3, "getBitString", "not a bit string ")?;
        match self.content() {
            [] => io("Invalid encoding: zero length bit string"),
            [0, bits @ ..] => Ok((bits.to_vec(), 0)),
            [unused @ 1..=7, first @ .., last] => Ok(([first, &[last & (0xff << unused)]].concat(), *unused)),
            [1..=7] => io("Not enough bytes in BitString"),
            _ => io("Invalid number of padding bits"),
        }
    }

    /// An object identifier in dotted form.
    pub fn oid(&self) -> Result<String> {
        self.check_tag(6, "getOID", "not an OID ")?;
        let content = self.content();
        if content.last().is_none_or(|b| b & 0x80 != 0) {
            return io("ObjectIdentifier() -- Invalid DER encoding, not ended");
        }
        let begins = |i: usize| i == 0 || content[i - 1] & 0x80 == 0;
        if (0..content.len()).any(|i| content[i] == 0x80 && begins(i)) {
            return io("ObjectIdentifier() -- Invalid DER encoding, useless extra octet detected");
        }
        let mut numbers: Vec<u128> = Vec::new();
        let mut number: u128 = 0;
        for b in content {
            number = number << 7 | u128::from(b & 0x7f);
            if b & 0x80 != 0 {
                continue;
            }
            if numbers.is_empty() {
                let first = (number / 40).min(2);
                numbers.extend([first, number - 40 * first]);
            } else {
                numbers.push(number);
            }
            number = 0;
        }
        Ok(numbers.iter().map(u128::to_string).collect::<Vec<_>>().join("."))
    }
}

fn header(tag: u8, length: usize) -> Vec<u8> {
    if length < 0x80 {
        return vec![tag, length as u8];
    }
    let bytes = length.to_be_bytes();
    let bytes = &bytes[bytes.iter().position(|b| *b != 0).unwrap_or(0)..];
    [&[tag, 0x80 | bytes.len() as u8], bytes].concat()
}

/// Writes a value.
pub fn write(tag: u8, content: &[u8]) -> Vec<u8> {
    [&header(tag, content.len()), content].concat()
}
