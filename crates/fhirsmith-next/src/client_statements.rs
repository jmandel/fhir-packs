//! Client copyright/licence statements collected during a request and sent in
//! `X-Copyright-Statement` HTTP response headers (mirroring upstream FHIRsmith
//! `tx/library/client-statements.js` and `OperationContext.addClientStatement`).

use std::cell::RefCell;

pub const HEADER_NAME: &str = "x-copyright-statement";

pub const SNOMED_CT_STATEMENT: &str = "This response includes content from SNOMED CT, which is copyright © 2002+ International Health Terminology Standards Development Organisation (IHTSDO), trading as SNOMED International, and distributed by agreement between SNOMED International and HL7. Use of SNOMED CT requires a licence.";

pub const CPT_STATEMENT: &str = "This response includes content from CPT, which is copyright © 2002+ American Medical Association, and distributed by agreement between AMA and HL7. AMA and CPT are registered trademarks of the American Medical Association.";

/// Encode a plain-text statement as an HTTP header value: UTF-8 percent-encoded for any
/// character `< 0x20` (encoded as `%20`), `>= 0x7f`, `%`, or `,`.
pub fn header_value(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut utf8 = [0u8; 4];
    for ch in text.chars() {
        let cp = ch as u32;
        if cp < 0x20 {
            out.push_str("%20");
        } else if cp >= 0x7f || ch == '%' || ch == ',' {
            for &b in ch.encode_utf8(&mut utf8).as_bytes() {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Default)]
struct State {
    list: Vec<&'static str>,
    recorders: Vec<Vec<&'static str>>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Request-scoped collector for `X-Copyright-Statement` notices.
pub struct Scope {
    previous: Option<State>,
}

impl Scope {
    pub fn start() -> Self {
        let previous = STATE.with_borrow_mut(|slot| slot.replace(State::default()));
        Self { previous }
    }

    pub fn statements(&self) -> Vec<&'static str> {
        STATE.with_borrow(|slot| {
            slot.as_ref()
                .map(|s| s.list.clone())
                .unwrap_or_default()
        })
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        STATE.with_borrow_mut(|slot| *slot = self.previous.take());
    }
}

/// Record that the current operation handed out content requiring `statement`.
/// Deduplicated in encounter order on the request and on every active nested recorder.
pub fn note(statement: &'static str) {
    if statement.is_empty() {
        return;
    }
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else {
            return;
        };
        if !state.list.contains(&statement) {
            state.list.push(statement);
        }
        for rec in &mut state.recorders {
            if !rec.contains(&statement) {
                rec.push(statement);
            }
        }
    });
}

/// RAII recorder for capturing distinct statements noted during a sub-operation
/// (e.g. an uncached `$expand`) without re-indenting the caller.
pub struct Recorder {
    active: bool,
}

impl Recorder {
    pub fn start() -> Self {
        let active = STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.recorders.push(Vec::new());
                true
            } else {
                false
            }
        });
        Self { active }
    }

    pub fn finish(mut self) -> Vec<&'static str> {
        if !self.active {
            return Vec::new();
        }
        self.active = false;
        STATE.with_borrow_mut(|slot| {
            slot.as_mut()
                .and_then(|state| state.recorders.pop())
                .unwrap_or_default()
        })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.active {
            STATE.with_borrow_mut(|slot| {
                if let Some(state) = slot.as_mut() {
                    state.recorders.pop();
                }
            });
        }
    }
}

/// Run `f` and return both its result and the distinct statements noted while it ran
/// (including any that had already been noted earlier in the request).
pub fn record<T>(f: impl FnOnce() -> T) -> (T, Vec<&'static str>) {
    let recorder = Recorder::start();
    let out = f();
    (out, recorder.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_value_encodes_non_ascii_commas_percent_and_controls() {
        assert_eq!(header_value("plain ASCII"), "plain ASCII");
        assert_eq!(header_value("a, b%c\nd\te"), "a%2C b%25c%20d%20e");
        assert!(header_value(SNOMED_CT_STATEMENT).contains("copyright %C2%A9 2002+"));
        assert!(!header_value(SNOMED_CT_STATEMENT).contains(','));
        assert!(header_value(CPT_STATEMENT).contains("copyright %C2%A9 2002+"));
        assert!(!header_value(CPT_STATEMENT).contains(','));
    }

    #[test]
    fn scope_deduplicates_and_records_nested_statements() {
        let scope = Scope::start();
        note(SNOMED_CT_STATEMENT);
        let (val, recorded) = record(|| {
            note(CPT_STATEMENT);
            note(SNOMED_CT_STATEMENT);
            42
        });
        assert_eq!(val, 42);
        assert_eq!(recorded, vec![CPT_STATEMENT, SNOMED_CT_STATEMENT]);
        assert_eq!(scope.statements(), vec![SNOMED_CT_STATEMENT, CPT_STATEMENT]);
    }
}
