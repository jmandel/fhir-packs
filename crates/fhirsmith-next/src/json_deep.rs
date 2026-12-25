//! JSON a request sends, read without serde_json's limit of 128 levels of nesting (a code
//! system whose concepts nest 60 levels deep is legal FHIR, and FHIRsmith reads concepts
//! nested up to 100 levels deep), but bounded: a text nested more than `MAX_DEPTH` levels is
//! refused before anything parses it (`too_deep`), so no reader, walker or drop of the value
//! recurses further than that.
use serde::de::DeserializeOwned;

/// The deepest nesting of arrays and objects a request's JSON may have.
pub const MAX_DEPTH: usize = 512;

/// The byte offset of the first `[` or `{` that opens a level deeper than `MAX_DEPTH`, the
/// text's strings stepped over; None when there is none. (A text that is not JSON is left
/// to the parser to refuse.)
pub fn too_deep(text: &[u8]) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const SPACES: u64 = 0x2020_2020_2020_2020;
    let has = |word: u64, byte: u8| {
        let x = word ^ (ONES * u64::from(byte));
        x.wrapping_sub(ONES) & !x & HIGHS != 0
    };
    let mut depth = 0usize;
    let mut i = 0;
    while i < text.len() {
        // Fast path for long runs of ASCII spaces (32 bytes per iteration).
        while i + 32 <= text.len() {
            let w0 = u64::from_ne_bytes(text[i..i + 8].try_into().unwrap());
            let w1 = u64::from_ne_bytes(text[i + 8..i + 16].try_into().unwrap());
            let w2 = u64::from_ne_bytes(text[i + 16..i + 24].try_into().unwrap());
            let w3 = u64::from_ne_bytes(text[i + 24..i + 32].try_into().unwrap());
            if (w0 ^ SPACES) | (w1 ^ SPACES) | (w2 ^ SPACES) | (w3 ^ SPACES) != 0 {
                break;
            }
            i += 32;
        }
        // (eight bytes at a time past what is neither a quote nor a bracket: whitespace,
        // numbers, literals)
        while i + 8 <= text.len() {
            let word = u64::from_le_bytes(text[i..i + 8].try_into().unwrap());
            if word == SPACES {
                i += 8;
                continue;
            }
            if b"\"[]{}".iter().any(|&b| has(word, b)) {
                break;
            }
            i += 8;
        }
        if i >= text.len() {
            break;
        }
        match text[i] {
            b'"' => {
                i += 1;
                loop {
                    i = quote_or_backslash(text, i);
                    if i >= text.len() || text[i] == b'"' {
                        break;
                    }
                    i += 2;
                }
            }
            b'[' | b'{' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Some(i);
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// The position of the first `"` or `\\` at or after `at` (the length when there is none),
/// eight bytes at a time.
fn quote_or_backslash(text: &[u8], mut at: usize) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    let has = |word: u64, byte: u8| {
        let x = word ^ (ONES * u64::from(byte));
        x.wrapping_sub(ONES) & !x & HIGHS != 0
    };
    while at + 8 <= text.len() {
        let word = u64::from_le_bytes(text[at..at + 8].try_into().unwrap());
        if has(word, b'"') || has(word, b'\\') {
            break;
        }
        at += 8;
    }
    while at < text.len() && text[at] != b'"' && text[at] != b'\\' {
        at += 1;
    }
    at
}

/// The message a body nested too deeply is refused with, its place given as serde_json
/// gives the place of an error.
pub fn too_deep_message(text: &[u8], at: usize) -> String {
    let before = &text[..at.min(text.len())];
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    let column = before.len()
        - before
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |n| n + 1)
        + 1;
    format!("Invalid JSON: nested more than {MAX_DEPTH} levels deep at line {line} column {column}")
}

/// `serde_json::from_str` without its nesting limit, for a text `too_deep` has passed (or
/// one made from such a text).
pub fn from_str<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    let mut reader = serde_json::Deserializer::from_str(text);
    reader.disable_recursion_limit();
    let value = T::deserialize(&mut reader)?;
    reader.end()?;
    Ok(value)
}

/// `from_str` of bytes.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> serde_json::Result<T> {
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    reader.disable_recursion_limit();
    let value = T::deserialize(&mut reader)?;
    reader.end()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(levels: usize) -> String {
        format!(
            "{{\"a\":{}\"x\\\"[\"{}}}",
            "[".repeat(levels - 1),
            "]".repeat(levels - 1)
        )
    }

    #[test]
    fn nesting_is_counted_outside_strings() {
        assert_eq!(too_deep(nested(MAX_DEPTH).as_bytes()), None);
        assert_eq!(too_deep(b"\"[[[[\""), None);
        let deeper = nested(MAX_DEPTH + 1);
        let at = too_deep(deeper.as_bytes()).unwrap();
        assert_eq!(&deeper[at..=at], "[");
        assert!(too_deep_message(deeper.as_bytes(), at).ends_with(&format!("column {}", at + 1)));
    }

    #[test]
    fn deeper_than_serde_json_reads() {
        let text = nested(MAX_DEPTH);
        assert!(serde_json::from_str::<serde_json::Value>(&text).is_err());
        let value: serde_json::Value = from_str(&text).unwrap();
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            text.replace(' ', "")
        );
    }
}
