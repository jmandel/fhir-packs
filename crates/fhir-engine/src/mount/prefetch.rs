//! Speculative reads only. No cache hit, miss or plan is a validation decision.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Inputs {
    sd: BTreeSet<String>,
    systems: BTreeSet<String>,
}
impl Inputs {
    fn resource(&mut self, name: &str) {
        self.sd
            .insert(format!("http://hl7.org/fhir/StructureDefinition/{name}"));
    }
    fn json(&mut self, v: &Value) {
        if self.sd.len() + self.systems.len() > 128 {
            return;
        }
        match v {
            Value::Array(a) => {
                for x in a {
                    self.json(x)
                }
            }
            Value::Object(m) => {
                if let Some(r) = v["resourceType"].as_str() {
                    self.resource(r)
                }
                if let Some(a) = v["meta"]["profile"].as_array() {
                    self.sd.extend(
                        a.iter()
                            .filter_map(Value::as_str)
                            .take(64)
                            .map(String::from),
                    )
                }
                for key in ["extension", "modifierExtension"] {
                    if let Some(a) = v[key].as_array() {
                        self.sd.extend(
                            a.iter()
                                .filter_map(|x| x["url"].as_str())
                                .take(64)
                                .map(String::from),
                        )
                    }
                }
                if let Some(s) = v["system"].as_str() {
                    self.systems.insert(s.into());
                }
                for x in m.values() {
                    self.json(x)
                }
            }
            _ => {}
        }
    }
    fn scan(&mut self, src: &[u8]) {
        if src.len() > 4 << 20 {
            return;
        }
        if src.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
            if let Ok(doc) = fhir_validator::xml::parse(src) {
                for i in 0..doc.nodes.len() {
                    if self.sd.len() + self.systems.len() > 128 {
                        break;
                    }
                    if let Some(e) = doc.element(i) {
                        let t = e.local();
                        if i == doc.root() || t.starts_with(|c: char| c.is_ascii_uppercase()) {
                            self.resource(t)
                        }
                        if let Some(s) = match t {
                            "extension" | "modifierExtension" => e.attr("url"),
                            "profile" | "system" => e.attr("value"),
                            _ => None,
                        } {
                            if t == "system" {
                                self.systems.insert(s.into());
                            } else {
                                self.sd.insert(s.into());
                            }
                        }
                    }
                }
            }
        } else if let Ok(v) = serde_json::from_slice(src) {
            self.json(&v)
        }
    }
}
fn plan(m: &Mounted, mut input: Inputs) -> Vec<Value> {
    let mut wants = BTreeMap::<u32, BTreeSet<u32>>::new();
    let mut seen = HashSet::new();
    for _ in 0..128 {
        let Some(key) = input.sd.pop_first() else {
            break;
        };
        let (url, v) = key
            .split_once('|')
            .map_or((key.as_str(), None), |(u, v)| (u, Some(v.to_owned())));
        let Some((h, rid)) = m.resolve((0, "StructureDefinition".into(), url.into(), v)) else {
            continue;
        };
        if !seen.insert((h, rid)) {
            continue;
        }
        if let Ok(pkg) = verified::package(h)
            && let Some(e) = pkg.row(rid)
        {
            let set = wants.entry(h).or_default();
            set.extend(e.first..e.first.saturating_add(e.count.min(32)));
            if let Some(b) = &e.base {
                input.sd.insert(b.clone());
            }
        }
    }
    for sys in input.systems {
        if let Some((h, _)) = m.resolve((0, "CodeSystem".into(), sys.clone(), None)) {
            wants.entry(h).or_default();
        }
        for f in m
            .files
            .values()
            .filter(|f| f.opening.is_some() && f.desc.identity[0] == sys)
        {
            if let Some(l) = f.handle {
                wants.entry(l).or_default();
            }
        }
    }
    let mut raw = vec![];
    for (h, set) in wants {
        verified::hint(h, &set, &mut raw)
    }
    let mut merged: Vec<(u32, u64, usize)> = vec![];
    for (h, o, n) in raw {
        if let Some((prev, off, len)) = merged.last_mut()
            && *prev == h
            && *off + *len as u64 + 8192 >= o
        {
            *len = (o - *off) as usize + n;
        } else {
            merged.push((h, o, n))
        }
    }
    let mut remaining = 2 << 20;
    merged
        .into_iter()
        .filter_map(|(handle, off, len)| {
            if len > remaining {
                return None;
            }
            remaining -= len;
            Some(json!({"handle":handle,"off":off,"len":len}))
        })
        .take(48)
        .collect()
}
#[unsafe(no_mangle)]
pub extern "C" fn wasm_plan_prefetch(p: *const u8, n: usize, q: *const u8, k: usize) -> i32 {
    let mut inputs = Inputs::default();
    if let Ok(s) = std::str::from_utf8(unsafe { slice_from_raw(q, k) }) {
        inputs.sd.extend(s.lines().take(64).map(String::from))
    }
    inputs.scan(unsafe { slice_from_raw(p, n) });
    let ranges = ENGINE.with_borrow(|e| {
        e.as_ref()
            .map(|e| plan(&e.mounted, inputs))
            .unwrap_or_default()
    });
    set_out_str(json!(ranges).to_string());
    1
}
