//! Reading text in UTF-8 that may be damaged, with as many replacement characters as Java's decoder gives. It takes
//! half of a surrogate pair, which has three bytes, for one fault; Rust's own functions take it for three.

use std::borrow::Cow;

fn continues(byte: Option<&u8>) -> bool {
    byte.is_some_and(|b| b & 0xc0 == 0x80)
}

/// How many bytes belong to the fault at the start of the text.
fn length_of_fault(b: &[u8]) -> usize {
    let second = b.get(1).copied().unwrap_or(0);
    let (has_second, size) = match b[0] {
        0xe0 => ((0xa0..=0xbf).contains(&second), 3),
        0xe1..=0xef => (continues(b.get(1)), 3),
        0xf0 => ((0x90..=0xbf).contains(&second), 4),
        0xf1..=0xf3 => (continues(b.get(1)), 4),
        0xf4 => ((0x80..=0x8f).contains(&second), 4),
        _ => return 1,
    };
    if !has_second {
        return 1;
    }
    2 + (2..size).take_while(|i| continues(b.get(*i))).count()
}

// JAVA-BUG(not-in-utf-8): nobody reports this. Right would be an error about the encoding of the content.
pub fn decode(mut bytes: &[u8]) -> Cow<'_, str> {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(rest) if out.is_empty() => return Cow::Borrowed(rest),
            Ok(rest) => return Cow::Owned(out + rest),
            Err(e) => {
                let (good, bad) = bytes.split_at(e.valid_up_to());
                out += std::str::from_utf8(good).unwrap_or_default();
                out.push('\u{fffd}');
                bytes = &bad[length_of_fault(bad)..];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn faults_are_counted_as_in_java() {
        let count = |b: &[u8]| decode(b).chars().filter(|c| *c == '\u{fffd}').count();
        assert_eq!([count(b"\xed\xa0\x80"), count(b"\xed\xa0A"), count(b"\xed\xb0")], [1, 1, 1]);
        assert_eq!([count(b"\xe0\x80\x80"), count(b"\xc0\x80"), count(b"\xf5\x80\x80\x80")], [3, 2, 4]);
        assert_eq!([count(b"\xe2\x82"), count(b"\xf0\x9f\x98"), count(b"\xf0\x9fA"), count(b"\xc3")], [1, 1, 1, 1]);
        assert_eq!(decode(b"a\xffb\xc3\xa9"), "a\u{fffd}b\u{e9}");
        assert_eq!(decode("\u{1f600}".as_bytes()), "\u{1f600}");
    }
}
