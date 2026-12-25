//! Direct packing for a deferred CodeSystem containing only plain concept strings.
//! The operation reader has already validated the resource. Any shape we cannot
//! represent here is left to the normal tree reader and concept walker.
use super::{ByteReader, Canon, ParseError, StrRef};
use crate::packed::Packed;
use serde_json::Value;
use std::borrow::Cow;

pub(crate) struct FlatConcepts<'a> {
    pub packed: Packed,
    pub codes: Vec<Cow<'a, str>>,
    pub has_display: bool,
}

pub(crate) struct FlatUpload<'a> {
    pub header: Value,
    pub concepts: FlatConcepts<'a>,
    pub digest: Option<[u8; 32]>,
}

impl<'a> FlatUpload<'a> {
    pub fn parse(bytes: &'a [u8], digest: bool) -> Option<Self> {
        let mut reader = ByteReader::new(bytes);
        if reader.peek() != Some(b'{') {
            return None;
        }
        reader.sink = digest.then(Canon::new);
        let mut flat = None;
        let mut header = reader
            .parse_object_with(|r, key, at| {
                if key != "concept" {
                    return r.parse_value();
                }
                flat = Some(r.flat_concepts(at).ok_or(ParseError::Fallback)?);
                // Keep a slot so the object reader still detects duplicate keys.
                Ok(Value::Null)
            })
            .ok()?;
        if reader.pos != bytes.len() || header["resourceType"] != "CodeSystem" {
            return None;
        }
        header.as_object_mut()?.shift_remove("concept")?;
        Some(Self {
            header,
            concepts: flat?,
            digest: reader.sink.map(|s| s.finish().0),
        })
    }
}

impl<'a> ByteReader<'a> {
    fn take_token(&mut self, token: u8) -> bool {
        self.skip_ws();
        if self.peek() != Some(token) {
            return false;
        }
        self.pos += 1;
        self.skip_ws();
        true
    }

    /// Copy unescaped string values with their original quotes. Escapes must
    /// be written in the same compact form as the general packer and digest.
    fn flat_node(&mut self, text: &mut Vec<u8>, has_display: &mut bool) -> Option<Cow<'a, str>> {
        if !self.take_token(b'{') {
            return None;
        }
        text.push(b'{');
        let mut code = None;
        let mut display = false;
        let mut definition = false;
        loop {
            let mark = self.str_buf.len();
            let key = self.read_str().ok()?;
            if !self.take_token(b':') {
                return None;
            }
            let from = self.pos;
            let value = self.read_str().ok()?;
            let s = self.str_ref_as_str(&value);
            match self.str_ref_as_str(&key) {
                "code" if code.is_none() && !s.is_empty() => {
                    text.extend_from_slice(br#""code":"#);
                    code = Some(match value {
                        StrRef::Span(_, raw) => Cow::Borrowed(raw),
                        StrRef::Escaped(..) => Cow::Owned(s.to_owned()),
                    });
                }
                "display" if !display => {
                    text.extend_from_slice(br#""display":"#);
                    display = true;
                    *has_display |= !s.is_empty();
                }
                "definition" if !definition => {
                    text.extend_from_slice(br#""definition":"#);
                    definition = true;
                }
                _ => return None,
            }
            match value {
                StrRef::Span(..) => text.extend_from_slice(&self.bytes[from..self.pos]),
                StrRef::Escaped(..) => serde_json::to_writer(&mut *text, s).ok()?,
            }
            self.str_buf.truncate(mark);
            if !self.take_token(b',') {
                break;
            }
            text.push(b',');
        }
        if !self.take_token(b'}') {
            return None;
        }
        text.push(b'}');
        code
    }

    fn flat_concepts(&mut self, at: usize) -> Option<FlatConcepts<'a>> {
        if !self.take_token(b'[') {
            return None;
        }
        let mut text = Vec::new();
        let mut starts = vec![0];
        let mut codes = Vec::new();
        let mut has_display = false;
        if let Some(sink) = &mut self.sink {
            sink.byte(b'[');
        }
        loop {
            let start = text.len();
            codes.push(self.flat_node(&mut text, &mut has_display)?);
            starts.push(u32::try_from(text.len()).ok()?);
            if let Some(sink) = &mut self.sink {
                if start != 0 {
                    sink.byte(b',');
                }
                sink.put(&text[start..]);
            }
            if !self.take_token(b',') {
                break;
            }
        }
        if !self.take_token(b']') {
            return None;
        }
        if let Some(sink) = &mut self.sink {
            sink.byte(b']');
            sink.comma = true;
        }
        Some(FlatConcepts {
            packed: Packed::flat(text, starts, at)?,
            codes,
            has_display,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexed::{Indexed, json_digest};

    fn compare(input: &str) {
        let tree: Value = serde_json::from_str(input).unwrap();
        for digest in [true, false] {
            let expected =
                Indexed::upload(crate::json_parse::parse_value_fast(input.as_bytes()).unwrap());
            let flat = FlatUpload::parse(input.as_bytes(), digest).expect("direct packing");
            assert_eq!(flat.digest, digest.then(|| json_digest(&tree).0));
            let actual = Indexed::upload_flat(flat);
            assert_eq!(actual.order(), expected.order());
            assert_eq!(actual.packed_depth(), expected.packed_depth());
            assert_eq!(actual.declared(), expected.declared());
            assert_eq!(actual.text_languages(), expected.text_languages());
            assert_eq!(actual.unknown_modifier(), expected.unknown_modifier());
            assert_eq!(actual.held_bytes(), expected.held_bytes());
            assert_eq!(actual.resource.to_string(), expected.resource.to_string());
            assert_eq!(
                actual.resource_with_concepts().to_string(),
                tree.to_string()
            );
            for code in actual.order() {
                assert_eq!(actual.fact(code), expected.fact(code));
                assert_eq!(
                    actual.fact(&code.to_lowercase()),
                    expected.fact(&code.to_lowercase())
                );
            }
        }
    }

    #[test]
    fn plain_strings_preserve_digest_order_and_facts() {
        compare(
            r#"{"concept":[{"code":"a"},{"code":"b","display":""}],"resourceType":"CodeSystem"}"#,
        );
        compare(
            r#"{"resourceType":"CodeSystem", "language":"FR-ca","caseSensitive":false,
            "concept":[{"display":"Caf\u00e9 \ud83e\uddec","code":"\u0041"},
                       {"code":"a","definition":"\"\\\n\u0001"},
                       {"definition":"肺炎","c\u006fde":"A","display":"latest"}],
            "content":"complete","property":[{"code":"flag","type":"boolean"}],
            "modifierExtension":[{"url":"urn:unknown"}]}"#,
        );
        compare(
            r#"{"resourceType":"CodeSystem","content":"supplement","supplements":"urn:base",
            "concept":[{"code":"x","display":"old"},{"code":"x","display":"new"}]}"#,
        );
        let mut tree = serde_json::json!({"resourceType":"CodeSystem","content":"complete",
            "caseSensitive":true,"concept":[],"version":"v1"});
        tree["concept"] = (0..1024)
            .map(|i| serde_json::json!({"code":i.to_string(),"display":format!("Name {i}")}))
            .collect();
        compare(&tree.to_string());
    }

    #[test]
    fn a_late_property_skips_direct_packing_only_for_its_own_resource() {
        let body = br#"{"resourceType":"Parameters","parameter":[
            {"name":"tx-resource","resource":{"resourceType":"CodeSystem","concept":[{"code":"a"},{"code":"b","prop\u0065rty":[]}]}},
            {"resource":{"resourceType":"CodeSystem","concept":[{"code":"a","display":"Name"}]},"name":"tx-resource"}
        ]}"#;
        let parsed = crate::json_parse::parse_operation(
            body,
            crate::json_parse::ParseOpts {
                defer_tx: true,
                upload_bytes: 0,
                need_digest: false,
                check_known: None,
            },
        )
        .unwrap();
        let [rich, plain] = parsed.deferred_tx.as_slice() else {
            panic!("expected two deferred uploads")
        };
        assert!(rich.meta.complex_concepts);
        assert!(!plain.meta.complex_concepts);
    }

    #[test]
    fn complex_or_malformed_concepts_never_use_plain_packing() {
        for node in [
            r#"{"code":"b","concept":[]}"#,
            r#"{"code":"b","property":[]}"#,
            r#"{"code":"b","designation":[]}"#,
            r#"{"code":"b","modifierExtension":[]}"#,
            r#"{"code":"b","extra":"x"}"#,
            r#"{"code":""}"#,
            r#"{"code":null}"#,
            r#"{"display":"no code"}"#,
            r#"{"code":"b","display":false}"#,
            r#"{"code":"b","co\u0064e":"c"}"#,
            "null",
        ] {
            let body =
                format!(r#"{{"resourceType":"CodeSystem","concept":[{{"code":"a"}},{node}]}}"#);
            assert!(FlatUpload::parse(body.as_bytes(), true).is_none(), "{node}");
        }
    }
}
