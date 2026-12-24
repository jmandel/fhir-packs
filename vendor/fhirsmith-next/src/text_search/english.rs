/*
Copyright (c) 2011, Chris Umbel

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
*/
//! English Porter rules used by Natural's porter_stemmer.js.
//! Its treatment of Y and its suffix table differ from Snowball English and older Porter variants.

fn vowel(c: u16) -> bool {
    matches!(c, 97 | 101 | 105 | 111 | 117)
}

fn categories(word: &str, groups: bool) -> Vec<u8> {
    let mut chars = word.encode_utf16().peekable();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        if vowel(c) {
            if groups {
                while chars.next_if(|&c| vowel(c)).is_some() {}
            }
            out.push(b'V');
        } else {
            if !groups || out.last() != Some(&b'C') {
                out.push(b'C');
            }
            if c != u16::from(b'y') {
                if groups {
                    while chars
                        .next_if(|&c| !vowel(c) && c != u16::from(b'y'))
                        .is_some()
                    {}
                }
                if chars.next_if_eq(&u16::from(b'y')).is_some() {
                    out.push(b'V');
                }
            }
        }
    }
    out
}

// Twice the JavaScript measure, preserving its half steps around Y-vowel sequences.
fn measure(word: &str) -> isize {
    if word.is_empty() {
        return -2;
    }
    let items = categories(word, true);
    items.len() as isize
        - isize::from(items.first() == Some(&b'C'))
        - isize::from(items.last() == Some(&b'V'))
}

fn short_cvc(word: &str) -> bool {
    !word.ends_with(['w', 'x', 'y']) && categories(word, false).ends_with(b"CVC")
}

fn replace_suffixes(word: &mut String, rules: &[(&str, &str)]) {
    for &(suffix, next) in rules {
        if let Some(root) = word.strip_suffix(suffix)
            && measure(root) > 0
        {
            word.truncate(root.len());
            word.push_str(next);
            return;
        }
    }
}

pub(super) fn stem(input: &str) -> String {
    let mut word = input.to_owned();
    if word.encode_utf16().count() < 3 {
        return word;
    }
    if word.ends_with("sses") || word.ends_with("ies") {
        word.truncate(word.len() - 2);
    } else if word.ends_with('s') && !word.ends_with("ss") {
        word.pop();
    }

    if let Some(root) = word.strip_suffix("eed") {
        if measure(root) > 0 {
            word.pop();
        }
    } else if let Some(root) = word.strip_suffix("ed").or_else(|| word.strip_suffix("ing"))
        && categories(root, true).contains(&b'V')
    {
        word.truncate(root.len());
        if word.ends_with("at") || word.ends_with("bl") || word.ends_with("iz") {
            word.push('e');
        } else {
            let mut chars = word.chars().rev();
            let last = chars.next();
            if last == chars.next()
                && last.is_some_and(|c| c.len_utf16() == 1 && !"aeioulsz".contains(c))
            {
                word.pop();
            } else if measure(&word) == 2 && short_cvc(&word) {
                word.push('e');
            }
        }
    }

    if word.ends_with('y') {
        let groups = categories(&word, true);
        if groups[..groups.len() - 1].contains(&b'V') {
            word.pop();
            word.push('i');
        }
    }
    replace_suffixes(
        &mut word,
        &[
            ("ational", "ate"),
            ("tional", "tion"),
            ("enci", "ence"),
            ("anci", "ance"),
            ("izer", "ize"),
            ("abli", "able"),
            ("bli", "ble"),
            ("alli", "al"),
            ("entli", "ent"),
            ("eli", "e"),
            ("ousli", "ous"),
            ("ization", "ize"),
            ("ation", "ate"),
            ("ator", "ate"),
            ("alism", "al"),
            ("iveness", "ive"),
            ("fulness", "ful"),
            ("ousness", "ous"),
            ("aliti", "al"),
            ("iviti", "ive"),
            ("biliti", "ble"),
            ("logi", "log"),
        ],
    );
    replace_suffixes(
        &mut word,
        &[
            ("icate", "ic"),
            ("ative", ""),
            ("alize", "al"),
            ("iciti", "ic"),
            ("ical", "ic"),
            ("ful", ""),
            ("ness", ""),
        ],
    );
    // Longest applicable suffix, with ion only after s or t.
    let root = [
        "al", "ance", "ence", "er", "ic", "able", "ible", "ant", "ement", "ment", "ent", "ou",
        "ism", "ate", "iti", "ous", "ive", "ize",
    ]
    .iter()
    .filter_map(|s| word.strip_suffix(s))
    .filter(|r| !r.is_empty())
    .min_by_key(|r| r.len())
    .or_else(|| {
        word.strip_suffix("ion")
            .filter(|r| r.len() > 1 && r.ends_with(['s', 't']))
    });
    if let Some(root) = root
        && measure(root) > 2
    {
        word.truncate(root.len());
    }
    if let Some(root) = word.strip_suffix('e') {
        let m = measure(root);
        if m > 2 || (m == 2 && !short_cvc(root)) {
            word.pop();
        }
    }
    if word.ends_with("ll") && measure(&word) > 2 {
        word.pop();
    }
    word
}

#[cfg(test)]
mod tests {
    use super::stem;

    #[test]
    fn natural_porter_inflections_and_non_ascii_tokens() {
        for (word, expected) in [
            ("skies", "ski"),
            ("sky", "sky"),
            ("analogies", "analog"),
            ("assemblies", "assembl"),
            ("relational", "relat"),
            ("sensitiveness", "sensit"),
            ("abruptly", "abruptli"),
            ("123", "123"),
            ("β2", "β2"),
            ("अम्", "अम्"),
            ("λsses", "λss"),
        ] {
            assert_eq!(stem(word), expected, "{word}");
        }
    }
}
