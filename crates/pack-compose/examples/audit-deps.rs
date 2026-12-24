// Reuse the composer's release aliases and moving version rules for the static audit.
use pack_compose::resolve_dep_version_in_snapshot;
use std::collections::BTreeMap;

fn main() {
    let raw = std::fs::read(std::env::args().nth(1).expect("snapshot.json")).unwrap();
    let registry = pack_trust::parse_strict_registry_snapshot(&raw).unwrap();
    let mut edges = BTreeMap::new();
    for row in registry
        .versions
        .iter()
        .filter(|r| r.release == "R4" && r.ready == Some(true))
    {
        for [id, spec] in &row.deps {
            edges.entry(format!("{id}#{spec}")).or_insert_with(|| {
                resolve_dep_version_in_snapshot(&registry, id, spec, "R4", false)
                    .map(|(name, _, r)| format!("{name}#{}", r.version))
                    .unwrap_or_else(|_| format!("{id}#{spec}"))
            });
        }
    }
    println!("{}", serde_json::to_string(&edges).unwrap());
}
