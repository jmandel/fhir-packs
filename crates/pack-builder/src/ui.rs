//! Browsing hints only. The composer never consults the optional sidecar.
use pack_trust::{RegistryEditionRow, RegistrySnapshot};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ui {
    systems: Vec<String>,
    external_systems: Vec<Vec<u32>>,
    titles: Vec<String>,
}

fn families(editions: &[RegistryEditionRow]) -> Vec<&str> {
    editions
        .iter()
        .map(|e| e.system.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
impl Ui {
    pub fn restore(base: &mut RegistrySnapshot, sidecar: Option<Self>) -> Result<(), String> {
        let order = families(&base.editions);
        if let Some(s) = sidecar {
            if s.external_systems.len() != base.versions.len()
                || s.titles.len() != base.packages.len()
            {
                return Err("wrong UI snapshot dimensions".into());
            }
            for (p, t) in base.packages.iter_mut().zip(s.titles) {
                p.title = t
            }
            for (v, ids) in base.versions.iter_mut().zip(s.external_systems) {
                for i in ids {
                    v.external_systems.push(
                        s.systems
                            .get(i as usize)
                            .ok_or("invalid UI system")?
                            .clone(),
                    )
                }
            }
        } else {
            // A headless incremental build can still remap existing bits if
            // adding a new family changes the sorted family order.
            for v in &mut base.versions {
                for (i, k) in order.iter().enumerate().take(32) {
                    if v.edition_families_mask & (1u32 << i) != 0 {
                        v.external_systems.push(k.to_string())
                    }
                }
            }
        }
        Ok(())
    }
    pub fn split(s: &mut RegistrySnapshot) -> Result<Self, String> {
        let order = families(&s.editions);
        if order.len() > 32 {
            return Err("more than 32 edition families".into());
        }
        let mut bits = BTreeMap::new();
        for e in &s.editions {
            let bit = 1u32 << order.binary_search(&e.system.as_str()).unwrap();
            for key in std::iter::once(&e.system).chain(&e.aliases) {
                *bits.entry(key.as_str()).or_insert(0) |= bit;
            }
        }
        let mut systems = vec![];
        let mut by_name = BTreeMap::new();
        let mut external_systems = vec![];
        for v in &mut s.versions {
            v.edition_families_mask = 0;
            let mut ids = vec![];
            for uri in &v.external_systems {
                let system = uri.split(['|', '?', '#']).next().unwrap();
                v.edition_families_mask |= bits.get(system).copied().unwrap_or(0);
                ids.push(*by_name.entry(uri).or_insert_with(|| {
                    systems.push(uri.clone());
                    systems.len() as u32 - 1
                }));
            }
            external_systems.push(ids)
        }
        let titles = s
            .packages
            .iter_mut()
            .map(|p| std::mem::take(&mut p.title))
            .collect();
        Ok(Self {
            systems,
            external_systems,
            titles,
        })
    }
}
