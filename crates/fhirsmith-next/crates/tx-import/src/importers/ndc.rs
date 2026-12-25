//! Pure-Rust NDC -> `tx-terminology/1` edition importer.
//!
//! Direct port of `tools/convert_ndc_edition.py`, converting FHIRsmith's NDC SQLite
//! database (`ndc-YYYYMMDD.db`) into a standalone `tx-terminology/1` edition file.

use super::sql_util::{cmp_sql_value, sql_to_opt_string, sql_to_required_string};
use crate::writer::{
    PropertySpec, Result, Writer, check_dest_overwrite, id_value, open_readonly, source_info,
};
use rusqlite::{
    Connection, params,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

const SYSTEM: &str = "http://hl7.org/fhir/sid/ndc";
/// `cs-ndc.js` `NDC_CODE11_PREFERENCE`: the package an 11-digit code shared by two packages means.
const CODE11_PREFERENCE: &str = "Active DESC, LastSeen DESC, NDCKey";
/// The properties `cs-ndc.js extendLookup` reports, before the FDA ones (`NDCProperties`).
const CORE: &[&str] = &[
    "code-type",
    "description",
    "synonym",
    "product",
    "type",
    "active",
    "trade-name",
    "dose-form",
    "route",
    "company",
    "category",
    "generic",
];
/// Filter-only property: whether a code is a product or a package (`cs-ndc.js` filter `kind`).
const KIND: &str = "kind";
/// Properties `cs-ndc.js` filters on (`inactive` is the concept's status).
const FILTERED: &[&str] = &["kind", "category", "code-type"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EntityKey {
    Product(i64),
    Package(i64),
}

struct ProductRow {
    key: i64,
    code: String,
    active: bool,
    product_type: Option<i64>,
    trade_name: Option<String>,
    suffix: Option<String>,
    dose_form: Option<i64>,
    route: Option<i64>,
    company: Option<i64>,
    category: Option<String>,
    generics: Option<String>,
}

struct PackageRow {
    key: i64,
    product_key: i64,
    code: String,
    code11: Option<String>,
    active: bool,
    description: Option<String>,
}

/// `cs-ndc.js ndcVersionName`: `YYYY-MM-DD` is reported as `YYYYMMDD`.
fn version_name(version: &str) -> String {
    let b = version.as_bytes();
    let is_iso_date = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit);
    if is_iso_date {
        version.replace('-', "")
    } else {
        version.to_owned()
    }
}

fn product_display(trade: Option<&str>, suffix: Option<&str>) -> String {
    let trade = trade.unwrap_or("");
    let suffix = suffix.unwrap_or("");
    let s = if !suffix.is_empty() {
        format!("{trade} {suffix} (product)")
    } else {
        format!("{trade} (product)")
    };
    s.trim().to_owned()
}

fn package_display(trade: Option<&str>, suffix: Option<&str>, description: Option<&str>) -> String {
    let mut display = trade.unwrap_or("").to_owned();
    if let Some(suf) = suffix
        && !suf.is_empty()
    {
        display.push(' ');
        display.push_str(suf);
    }
    if let Some(desc) = description
        && !desc.is_empty()
    {
        display.push_str(", ");
        display.push_str(desc);
    }
    display.push_str(" (package)");
    display.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn load_lookup(src: &Connection, table: &str) -> Result<HashMap<i64, String>> {
    let sql = format!("SELECT NDCKey, Name FROM {table}");
    let mut stmt = src.prepare(&sql).map_err(|e| e.to_string())?;
    let mut q = stmt.query([]).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    while let Some(r) = q.next().map_err(|e| e.to_string())? {
        let k: i64 = r.get(0).map_err(|e| e.to_string())?;
        if let Some(name) = sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)? {
            out.insert(k, name);
        }
    }
    Ok(out)
}

/// A literal row: concept, property id, group, value, seq.
type LiteralRow = (u32, i64, i64, String, i64);

/// The literal rows of one concept from its properties in report order (`cs-ndc.js` lists a
/// concept's `NDCProperties` rows in rowid order). Empty values are not reported
/// (`#addProperty`). `seq` numbers the concept's values of one property in that order (0, 1,
/// ...), the order `order.literals` `stored` lists them in. A value repeated within one property
/// is kept, as upstream lists it again; the primary key needs its copies apart, so `group_id`
/// counts the copies of that value (0 for the first).
fn literal_rows_of(
    c: u32,
    pid: &HashMap<String, i64>,
    props: &[(&str, Option<&str>)],
    out: &mut Vec<LiteralRow>,
) {
    let mut seq: HashMap<&str, i64> = HashMap::new();
    let mut copies: HashMap<(&str, &str), i64> = HashMap::new();
    for &(name, value) in props {
        let Some(v) = value else { continue };
        if v.is_empty() {
            continue;
        }
        let s = seq.entry(name).or_insert(-1);
        *s += 1;
        let g = copies.entry((name, v)).or_insert(-1);
        *g += 1;
        out.push((c, pid[name], *g, v.to_owned(), *s));
    }
}

/// Convert FHIRsmith's NDC SQLite database into a `tx-terminology/1` edition file.
///
/// If `dest_dir_or_file` ends with `.db`, writes directly to that path; otherwise writes
/// `dest_dir_or_file / (name_override or "ndc-<version>.db")`.
pub fn convert(
    source: &Path,
    dest_dir_or_file: &Path,
    name_override: Option<&str>,
) -> Result<Value> {
    let t0 = Instant::now();
    let src_info = source_info(source)?;
    let src = open_readonly(source)?;

    let raw_version_val: SqlValue = src
        .query_row(
            "SELECT Version FROM NDCVersion ORDER BY Version DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("query NDCVersion: {e}"))?;
    let raw_version = sql_to_opt_string(ValueRef::from(&raw_version_val))?.unwrap_or_default();
    let version = version_name(&raw_version);

    let dest = if dest_dir_or_file.extension().and_then(|e| e.to_str()) == Some("db") {
        dest_dir_or_file.to_path_buf()
    } else {
        std::fs::create_dir_all(dest_dir_or_file)
            .map_err(|e| format!("{}: {e}", dest_dir_or_file.display()))?;
        let fname = name_override
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("ndc-{version}.db"));
        dest_dir_or_file.join(fname)
    };
    check_dest_overwrite(&dest)?;

    let type_names = load_lookup(&src, "NDCProductTypes")?;
    let company_names = load_lookup(&src, "NDCOrganizations")?;
    let dose_form_names = load_lookup(&src, "NDCDoseForms")?;
    let route_names = load_lookup(&src, "NDCRoutes")?;

    let products: Vec<ProductRow> = {
        let mut stmt = src
            .prepare(
                "SELECT NDCKey, Code, Active, Type, TradeName, Suffix, DoseForm, Route, Company, \
                 Category, Generics FROM NDCProducts ORDER BY NDCKey",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            out.push(ProductRow {
                key: r.get(0).map_err(|e| e.to_string())?,
                code: sql_to_required_string(
                    r.get_ref(1).map_err(|e| e.to_string())?,
                    "NDCProducts.Code",
                )?,
                active: r.get::<_, i64>(2).map_err(|e| e.to_string())? == 1,
                product_type: r.get(3).map_err(|e| e.to_string())?,
                trade_name: sql_to_opt_string(r.get_ref(4).map_err(|e| e.to_string())?)?,
                suffix: sql_to_opt_string(r.get_ref(5).map_err(|e| e.to_string())?)?,
                dose_form: r.get(6).map_err(|e| e.to_string())?,
                route: r.get(7).map_err(|e| e.to_string())?,
                company: r.get(8).map_err(|e| e.to_string())?,
                category: sql_to_opt_string(r.get_ref(9).map_err(|e| e.to_string())?)?,
                generics: sql_to_opt_string(r.get_ref(10).map_err(|e| e.to_string())?)?,
            });
        }
        out
    };

    let packages: Vec<PackageRow> = {
        let mut stmt = src
            .prepare(
                "SELECT NDCKey, ProductKey, Code, Code11, Active, Description \
                 FROM NDCPackages ORDER BY NDCKey",
            )
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            out.push(PackageRow {
                key: r.get(0).map_err(|e| e.to_string())?,
                product_key: r.get(1).map_err(|e| e.to_string())?,
                code: sql_to_required_string(
                    r.get_ref(2).map_err(|e| e.to_string())?,
                    "NDCPackages.Code",
                )?,
                code11: sql_to_opt_string(r.get_ref(3).map_err(|e| e.to_string())?)?,
                active: r.get::<_, i64>(4).map_err(|e| e.to_string())? == 1,
                description: sql_to_opt_string(r.get_ref(5).map_err(|e| e.to_string())?)?,
            });
        }
        out
    };

    // The package each 11-digit code means
    let mut owner: HashMap<String, i64> = HashMap::new();
    {
        let sql = format!("SELECT NDCKey, Code11 FROM NDCPackages ORDER BY {CODE11_PREFERENCE}");
        let mut stmt = src.prepare(&sql).map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let key: i64 = r.get(0).map_err(|e| e.to_string())?;
            if let Some(code11) = sql_to_opt_string(r.get_ref(1).map_err(|e| e.to_string())?)?
                && !code11.is_empty()
            {
                owner.entry(code11).or_insert(key);
            }
        }
    }

    let by_product: HashMap<i64, usize> = products
        .iter()
        .enumerate()
        .map(|(idx, p)| (p.key, idx))
        .collect();

    // FHIRsmith lists a selection as products, then packages, each in NDCKey order. Concept ids
    // put the active concepts first (the format's rule); ix_order keeps FHIRsmith's order.
    let mut listing: Vec<EntityKey> = Vec::with_capacity(products.len() + packages.len());
    let mut active_set: HashSet<EntityKey> = HashSet::new();
    for p in &products {
        let ek = EntityKey::Product(p.key);
        listing.push(ek);
        if p.active {
            active_set.insert(ek);
        }
    }
    for k in &packages {
        let ek = EntityKey::Package(k.key);
        listing.push(ek);
        if k.active {
            active_set.insert(ek);
        }
    }

    let mut numbered: Vec<EntityKey> = Vec::with_capacity(listing.len());
    for &ek in &listing {
        if active_set.contains(&ek) {
            numbered.push(ek);
        }
    }
    let n_active = numbered.len();
    for &ek in &listing {
        if !active_set.contains(&ek) {
            numbered.push(ek);
        }
    }
    let n = numbered.len();
    let cid_map: HashMap<EntityKey, u32> = numbered
        .iter()
        .enumerate()
        .map(|(i, &ek)| (ek, (i + 1) as u32))
        .collect();

    let mut w = Writer::create(&dest)?;
    let resource = json!({
        "resourceType": "CodeSystem",
        "id": "x-ndc",
        "url": SYSTEM,
        "version": version,
        "status": "active",
        "content": "complete",
    });
    w.db.execute(
        "INSERT INTO code_system (cs_id,uri,version,name,title,description,release_date,content,\
         case_sensitive,default_language,served,concept_count,active_count,resource) \
         VALUES (1,?1,?2,?3,?4,?5,?6,'complete',1,'en',1,?7,?8,?9)",
        params![
            SYSTEM,
            &version,
            "NDC Codes",
            "National Drug Code (NDC) Directory",
            "National Drug Code (NDC) Directory",
            &raw_version,
            n as i64,
            n_active as i64,
            resource.to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;

    let filters = json!([
        {"code": "inactive", "operator": ["="], "values": ["true", "false"]},
        {"code": "kind", "operator": ["="], "values": ["product", "package"]},
        {"code": "category", "operator": ["=", "in"]},
        {"code": "code-type", "operator": ["="], "values": ["10-digit", "11-digit", "product"]},
    ]);
    for (key, value) in meta() {
        w.set_meta(key, value);
    }
    w.behaviour("filters", &filters);

    // Databases from before the importer recorded FDA properties (e.g. ndc-20211101.db)
    // do not have an `NDCProperties` table (`cs-ndc.js` checks `sqlite_master`).
    let has_properties: bool = src
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='NDCProperties')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;

    let extra_names: Vec<String> = if has_properties {
        let mut stmt = src
            .prepare("SELECT Name FROM NDCProperties GROUP BY Name ORDER BY min(rowid)")
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };

    let mut pid: HashMap<String, i64> = HashMap::new();
    let mut prop_order: Vec<String> = CORE.iter().map(|&s| s.to_owned()).collect();
    prop_order.push(KIND.to_owned());
    for name in extra_names {
        if !CORE.contains(&name.as_str()) && name != KIND {
            prop_order.push(name);
        }
    }
    for code in prop_order {
        let spec = PropertySpec::new(&code, "literal")
            .fhir_type("string")
            .filterable(FILTERED.contains(&code.as_str()));
        let id = w.add_property(spec);
        pid.insert(code, id);
    }
    let code11_scheme = w.add_property(PropertySpec::new("code11", "identifier").filterable(false));
    // a name both a package's and its product's NDCProperties rows have, with a rank of its own on
    // a package that has its own value (`PACKAGE_OWN_RANKS`): the package's own values again, under
    // the internal literal `package:<name>` the rank rule reads (cs-ndc.js lists a package's own
    // rows before its product's)
    let mut package_own: HashMap<String, String> = HashMap::new();
    if has_properties {
        for (name, _) in PACKAGE_OWN_RANKS {
            let both: bool = src
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM NDCProperties WHERE Name=?1 AND IsPackage=1) \
                     AND EXISTS(SELECT 1 FROM NDCProperties WHERE Name=?1 AND IsPackage=0)",
                    [name],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if both {
                let code = package_own_property(name);
                let id = w.add_property(
                    PropertySpec::new(&code, "literal")
                        .fhir_type("string")
                        .filterable(false),
                );
                pid.insert(code.clone(), id);
                package_own.insert((*name).to_owned(), code);
            }
        }
    }

    type NdcExtras = HashMap<(i64, i64), Vec<(String, Option<String>)>>;
    let mut extras: NdcExtras = HashMap::new();
    if has_properties {
        let mut stmt = src
            .prepare("SELECT NDCKey, IsPackage, Name, Value FROM NDCProperties ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let mut q = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let key: i64 = r.get(0).map_err(|e| e.to_string())?;
            let is_package: i64 = r.get(1).map_err(|e| e.to_string())?;
            let name: String = r.get(2).map_err(|e| e.to_string())?;
            let val = sql_to_opt_string(r.get_ref(3).map_err(|e| e.to_string())?)?;
            extras
                .entry((is_package, key))
                .or_default()
                .push((name, val));
        }
    }

    let mut concept_rows: Vec<(u32, String, i64, String)> = Vec::with_capacity(n);
    let mut item_rows: Vec<(u32, String)> = Vec::with_capacity(n);
    let mut literal_rows: Vec<LiteralRow> = Vec::new();
    let mut identifier_rows: Vec<(i64, SqlValue, u32, i64)> = Vec::new();

    let push_literals = |c: u32, props: &[(&str, Option<&str>)], out: &mut Vec<LiteralRow>| {
        literal_rows_of(c, &pid, props, out)
    };

    let empty_extras: Vec<(String, Option<String>)> = Vec::new();

    for p in &products {
        let c = cid_map[&EntityKey::Product(p.key)];
        let display = product_display(p.trade_name.as_deref(), p.suffix.as_deref());
        concept_rows.push((c, p.code.clone(), i64::from(p.active), display.clone()));
        item_rows.push((c, display.trim().to_owned()));

        let prod_extras = extras.get(&(0, p.key)).unwrap_or(&empty_extras);
        let mut props: Vec<(&str, Option<&str>)> = Vec::with_capacity(11 + prod_extras.len());
        props.push(("code-type", Some("product")));
        props.push(("description", Some(display.as_str())));
        props.push((
            "type",
            p.product_type
                .and_then(|k| type_names.get(&k).map(String::as_str)),
        ));
        props.push(("active", Some(if p.active { "true" } else { "false" })));
        props.push(("trade-name", p.trade_name.as_deref()));
        props.push((
            "dose-form",
            p.dose_form
                .and_then(|k| dose_form_names.get(&k).map(String::as_str)),
        ));
        props.push((
            "route",
            p.route
                .and_then(|k| route_names.get(&k).map(String::as_str)),
        ));
        props.push((
            "company",
            p.company
                .and_then(|k| company_names.get(&k).map(String::as_str)),
        ));
        props.push(("category", p.category.as_deref()));
        props.push(("generic", p.generics.as_deref()));
        props.push((KIND, Some("product")));
        for (name, val) in prod_extras {
            props.push((name.as_str(), val.as_deref()));
        }
        push_literals(c, &props, &mut literal_rows);
    }

    for k in &packages {
        let &prod_idx = by_product.get(&k.product_key).ok_or_else(|| {
            format!(
                "NDC package {} (NDCKey {}) references missing ProductKey {}",
                k.code, k.key, k.product_key
            )
        })?;
        let p = &products[prod_idx];
        let c = cid_map[&EntityKey::Package(k.key)];
        let display = package_display(
            p.trade_name.as_deref(),
            p.suffix.as_deref(),
            k.description.as_deref(),
        );
        concept_rows.push((c, k.code.clone(), i64::from(k.active), display.clone()));
        item_rows.push((c, display.trim().to_owned()));

        let owns = k
            .code11
            .as_deref()
            .filter(|s| !s.is_empty())
            .is_some_and(|c11| owner.get(c11) == Some(&k.key));
        let own = extras.get(&(1, k.key)).unwrap_or(&empty_extras);
        let own_names: HashSet<&str> = own.iter().map(|(name, _)| name.as_str()).collect();
        let prod_extras = extras.get(&(0, k.product_key)).unwrap_or(&empty_extras);

        let mut props: Vec<(&str, Option<&str>)> =
            Vec::with_capacity(13 + own.len() + prod_extras.len());
        props.push(("code-type", Some("10-digit")));
        props.push(("synonym", if owns { k.code11.as_deref() } else { None }));
        props.push(("description", Some(display.as_str())));
        props.push(("product", Some(p.code.as_str())));
        props.push((
            "type",
            p.product_type
                .and_then(|key| type_names.get(&key).map(String::as_str)),
        ));
        props.push(("active", Some(if k.active { "true" } else { "false" })));
        props.push(("trade-name", p.trade_name.as_deref()));
        props.push((
            "dose-form",
            p.dose_form
                .and_then(|key| dose_form_names.get(&key).map(String::as_str)),
        ));
        props.push((
            "route",
            p.route
                .and_then(|key| route_names.get(&key).map(String::as_str)),
        ));
        props.push((
            "company",
            p.company
                .and_then(|key| company_names.get(&key).map(String::as_str)),
        ));
        props.push(("category", p.category.as_deref()));
        props.push(("generic", p.generics.as_deref()));
        props.push((KIND, Some("package")));
        for (name, val) in own {
            props.push((name.as_str(), val.as_deref()));
        }
        for (name, val) in own {
            if let Some(code) = package_own.get(name) {
                props.push((code.as_str(), val.as_deref()));
            }
        }
        for (name, val) in prod_extras {
            if !own_names.contains(name.as_str()) {
                props.push((name.as_str(), val.as_deref()));
            }
        }
        push_literals(c, &props, &mut literal_rows);

        if let Some(ref c11) = k.code11
            && !c11.is_empty()
            && c11 != &k.code
        {
            // The package a shared 11-digit code means answers it (resolves 2); the other keeps it
            // as a fact only (resolves 0).
            identifier_rows.push((code11_scheme, id_value(c11), c, if owns { 2 } else { 0 }));
        }
    }

    concept_rows.sort_by_key(|r| r.0);
    item_rows.sort_by_key(|r| r.0);
    literal_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    identifier_rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| cmp_sql_value(&a.1, &b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    {
        let mut ins_concept =
            w.db.prepare("INSERT INTO concept VALUES (?1, 1, ?2, ?3, ?4)")
                .map_err(|e| e.to_string())?;
        for (c, code, act, disp) in &concept_rows {
            ins_concept
                .execute(params![*c as i64, code, act, disp])
                .map_err(|e| e.to_string())?;
        }
    }
    {
        let mut ins_item = w
            .db
            .prepare(
                "INSERT INTO item (id,concept_id,kind,external_id,cs_id,language,use_id,text,active,preferred,rank) \
                 VALUES (?1,?2,0,NULL,1,'en',NULL,?3,1,1,NULL)",
            )
            .map_err(|e| e.to_string())?;
        for (i, (c, text)) in item_rows.iter().enumerate() {
            ins_item
                .execute(params![(n + 1 + i) as i64, *c as i64, text])
                .map_err(|e| e.to_string())?;
        }
    }
    let literal_count = literal_rows.len();
    {
        let mut ins_lit =
            w.db.prepare(
                "INSERT INTO literal (subject_id, property_id, group_id, value, active, seq) \
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            )
            .map_err(|e| e.to_string())?;
        for (c, prop, grp, val, seq) in &literal_rows {
            ins_lit
                .execute(params![*c as i64, prop, grp, val, seq])
                .map_err(|e| e.to_string())?;
        }
    }
    let identifier_count = identifier_rows.len();
    let answered_identifiers = identifier_rows.iter().filter(|r| r.3 == 2).count();
    {
        let mut ins_id =
            w.db.prepare("INSERT OR IGNORE INTO identifier VALUES (?1, ?2, ?3, ?4)")
                .map_err(|e| e.to_string())?;
        for (prop, val, c, resolves) in &identifier_rows {
            ins_id
                .execute(params![prop, val, *c as i64, resolves])
                .map_err(|e| e.to_string())?;
        }
    }

    // FHIRsmith's listing order (derived by this converter): walk = the listing, rank[id] = place,
    // ids[place] = id (rank and ids of length N+1, as the JS order builder writes them).
    let walk: Vec<u32> = listing.iter().map(|ek| cid_map[ek]).collect();
    let mut rank = vec![0u32; n + 1];
    for (position, &c) in walk.iter().enumerate() {
        rank[c as usize] = position as u32;
    }
    let mut ids = Vec::with_capacity(n + 1);
    ids.extend_from_slice(&walk);
    ids.push(0);
    w.write_order("walk", &walk, Some(n))?;
    w.write_order("rank", &rank, None)?;
    w.write_order("ids", &ids, None)?;

    let summary = json!({
        "concepts": n,
        "activeConcepts": n_active,
        "products": products.len(),
        "packages": packages.len(),
        "literals": literal_count,
        "identifiers": identifier_count,
        "answeredIdentifiers": answered_identifiers,
    });
    w.set_rules(catalog_rule);
    let done = w.finish("fhirsmith-next tx-import ndc", &[src_info], &summary)?;

    let mut out = Map::new();
    out.insert("path".into(), json!(dest.display().to_string()));
    out.insert("version".into(), json!(version));
    if let Some(obj) = summary.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if let Some(obj) = done.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    out.insert("seconds".into(), json!(elapsed));
    Ok(Value::Object(out))
}

/// The NDCProperties names a package's own value of ranks apart from its product's (cs-ndc.js
/// lists a package's own rows, then its product's for the names it has none of): the rank of the
/// package's own value. The product's value keeps the name's rank in `reading`'s order.
const PACKAGE_OWN_RANKS: &[(&str, i64)] = &[("ndc_exclude_flag", 23)];

/// The internal literal holding a package's own values of `name` (`PACKAGE_OWN_RANKS`).
fn package_own_property(name: &str) -> String {
    format!("package:{name}")
}

/// NDC's FHIR reading (docs/format-round4-spec.md 7.6): the cs-ndc.js `$lookup` / `$expand`
/// property order (`lookup_rank`, with `expansion_rank` left NULL so `$expand property=*`
/// matches classic `cs-ndc.js` in both Rust and `sqlite-v2` JS), 11-digit forms through the
/// `code11` scheme.
pub fn reading() -> crate::reading::SystemReading {
    use crate::reading::{Filters, Row, Sel, SystemReading, filter, never, ranked};
    const ORDER: &[(&str, i64)] = &[
        ("code-type", 1),
        ("synonym", 2),
        ("description", 3),
        ("product", 4),
        ("type", 5),
        ("active", 6),
        ("trade-name", 7),
        ("dose-form", 8),
        ("route", 9),
        ("company", 10),
        ("category", 11),
        ("generic", 12),
        ("marketing_start_date", 20),
        ("marketing_end_date", 21),
        ("sample", 22),
        ("spl_id", 30),
        ("application_number", 31),
        ("active_ingredient", 32),
        ("pharm_class", 33),
        ("dea_schedule", 34),
        ("listing_expiration_date", 35),
        ("ndc_exclude_flag", 36),
        ("rxcui", 37),
        ("spl_set_id", 38),
        ("unii", 39),
        ("nui", 40),
        ("upc", 41),
        ("manufacturer_name", 42),
        ("is_original_packager", 43),
        ("pharm_class_epc", 44),
        ("pharm_class_moa", 45),
        ("pharm_class_cs", 46),
        ("pharm_class_pe", 47),
    ];
    let mut rows: Vec<Row> = ORDER
        .iter()
        .map(|&(code, rank)| ranked(Sel::Code(code), rank))
        .collect();
    rows.push(never(Sel::Code(KIND)));
    // (a package's own values of a name its product has too: read by the rank rule only)
    rows.push(Row {
        internal: true,
        ..never(Sel::CodeContains("package:"))
    });
    rows.push(Row {
        alias_literals: Some(r#"{"code-type":"11-digit","synonym":"{code}"}"#),
        ..never(Sel::Code("code11"))
    });
    SystemReading {
        rows,
        filters: [
            filter("inactive", &["="], "inactive").allowed(&["true", "false"]),
            filter(KIND, &["="], KIND)
                .allowed(&["product", "package"])
                .exact(),
            filter("category", &["=", "in"], "category").exact(),
            filter("code-type", &["="], "code-type")
                .allowed(&["10-digit", "11-digit", "product"])
                .exact(),
        ]
        .into_iter()
        .map(Filters::Row)
        .collect(),
        meta: vec![
            (
                "conceptStatus",
                json!([{"property": "active", "values": {"false": ["inactive"]}}]),
            ),
            (
                "order",
                json!({"expansion": ["stored"], "literals": ["property-id", "stored", "value"]}),
            ),
            ("version", json!({"match": "prefix"})),
            (
                "compatibility",
                // (a rule whose `package:` literal the release has no rows of is left out)
                json!({"lookupRankWhenConceptHas": PACKAGE_OWN_RANKS
                    .iter()
                    .map(|(name, rank)| json!({"property": name, "rank": rank,
                        "when": package_own_property(name)}))
                    .collect::<Vec<_>>()}),
            ),
        ],
        ..Default::default()
    }
}

/// The meta keys every NDC file gets; `behaviour.filters` is written from the release's categories.
pub fn meta() -> Vec<(&'static str, String)> {
    vec![
        ("behaviour.displayLanguage", json!("en-US").to_string()),
        // the order $lookup lists properties in (the order the reader applied before the key)
        (
            "behaviour.lookupOrder",
            json!({"ranks": {"CLASS": 0, "COMPONENT": 1, "PROPERTY": 2, "TIME_ASPCT": 3, "SYSTEM": 4,
                "SCALE_TYP": 5, "METHOD_TYP": 6, "AnswerList": 8, "parent": 9, "child": 9,
                "STATUS": 11, "RELATEDNAMES2": 12}, "concept": 8, "other": 10})
            .to_string(),
        ),
        // the names text search reads: the designations
        (
            "ix.ix_word.names",
            r#"{"items":{"designations":true}}"#.to_owned(),
        ),
        ("searchTieBreak", "code".to_owned()),
        // versions are snapshot dates (20261117)
        ("behaviour.versionAlgorithm", json!("date").to_string()),
        ("behaviour.preferredForLanguage", json!(true).to_string()),
        // An 11-digit code is a code of its own (cs-ndc.js locate), read with these values.
        (
            "behaviour.aliases",
            json!({"literals": {"code-type": "11-digit", "synonym": "{code}"}}).to_string(),
        ),
        ("behaviour.expansionOrder", json!("stored").to_string()),
    ]
}

/// The catalog `report` of an NDC property: `kind` is a filter
/// only (cs-ndc.js extendLookup never reports it).
fn report_of(code: &str, _shape: &str) -> Option<&'static str> {
    (code == KIND).then_some("never")
}

/// The importer's catalog rule for a property (`report_of`).
pub fn catalog_rule(code: &str, shape: &str) -> crate::writer::CatalogRule {
    crate::writer::CatalogRule {
        report: report_of(code, shape),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_rows_number_values_per_property_in_report_order() {
        let pid: HashMap<String, i64> = [("upc", 7), ("nui", 8)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        let mut out = Vec::new();
        literal_rows_of(
            1,
            &pid,
            &[
                ("upc", Some("0358151155774")),
                ("nui", Some("N2")),
                ("upc", Some("0358151156771")),
                ("upc", Some("")),
                ("upc", None),
                ("upc", Some("0358151155774")),
                ("nui", Some("N1")),
            ],
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                (1, 7, 0, "0358151155774".to_owned(), 0),
                (1, 8, 0, "N2".to_owned(), 0),
                (1, 7, 0, "0358151156771".to_owned(), 1),
                // a repeated value: listed again, its copy apart by group
                (1, 7, 1, "0358151155774".to_owned(), 2),
                (1, 8, 0, "N1".to_owned(), 1),
            ]
        );
    }

    /// A FHIRsmith NDC source: one product with four `upc` values out of value order, one
    /// package.
    fn source(path: &Path) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(
            "CREATE TABLE NDCProducts (NDCKey INTEGER NOT NULL PRIMARY KEY, Code TEXT NOT NULL, LastSeen TEXT,
               Active INTEGER NOT NULL, Type INTEGER NOT NULL, TradeName TEXT NOT NULL, Suffix TEXT NOT NULL,
               DoseForm INTEGER NOT NULL, Route INTEGER NOT NULL, StartDate TEXT, EndDate TEXT,
               Category TEXT NOT NULL, Company INTEGER NOT NULL, Generics TEXT);
             CREATE TABLE NDCPackages (NDCKey INTEGER NOT NULL PRIMARY KEY, ProductKey INTEGER NOT NULL,
               Code TEXT NOT NULL, Code11 TEXT NOT NULL, LastSeen TEXT, Active INTEGER NOT NULL,
               Description TEXT NOT NULL);
             CREATE TABLE NDCProductTypes (NDCKey INTEGER NOT NULL PRIMARY KEY, Name TEXT NOT NULL);
             CREATE TABLE NDCOrganizations (NDCKey INTEGER NOT NULL PRIMARY KEY, Name TEXT NOT NULL);
             CREATE TABLE NDCDoseForms (NDCKey INTEGER NOT NULL PRIMARY KEY, Name TEXT NOT NULL);
             CREATE TABLE NDCRoutes (NDCKey INTEGER NOT NULL PRIMARY KEY, Name TEXT NOT NULL);
             CREATE TABLE NDCProperties (NDCKey INTEGER NOT NULL, IsPackage INTEGER NOT NULL,
               Name TEXT NOT NULL, Value TEXT NOT NULL);
             CREATE TABLE NDCVersion (Version TEXT NOT NULL);
             INSERT INTO NDCVersion VALUES ('2026-11-17');
             INSERT INTO NDCProductTypes VALUES (4, 'HUMAN PRESCRIPTION DRUG');
             INSERT INTO NDCOrganizations VALUES (2289, 'Viatris');
             INSERT INTO NDCDoseForms VALUES (7, 'TABLET, FILM COATED');
             INSERT INTO NDCRoutes VALUES (5, 'ORAL');
             INSERT INTO NDCProducts VALUES (71545, '58151-155', '2026-11-17', 1, 4, 'Lipitor', '', 7, 5,
               '20240501', NULL, 'NDA', 2289, 'atorvastatin calcium');
             INSERT INTO NDCPackages VALUES (131368, 71545, '58151-155-77', '58151015577', '2026-11-17', 1,
               '90 TABLET, FILM COATED in 1 BOTTLE (58151-155-77)');
             INSERT INTO NDCProperties VALUES (71545, 0, 'upc', '0358151155774'),
               (71545, 0, 'upc', '0358151156771'), (71545, 0, 'upc', '0358151158775'),
               (71545, 0, 'upc', '0358151157778'), (131368, 1, 'ndc_exclude_flag', 'N');",
        )
        .unwrap();
    }

    #[test]
    fn upc_values_keep_the_source_row_order() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("ndc_src.db");
        source(&src);
        let dest = dir.path().join("ndc.db");
        convert(&src, &dest, None).unwrap();
        let db = open_readonly(&dest).unwrap();
        let order: Value = serde_json::from_str(
            &db.query_row("SELECT value FROM meta WHERE key='order'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(order["literals"], json!(["property-id", "stored", "value"]));
        for code in ["58151-155", "58151-155-77"] {
            let rows: Vec<(String, i64, Option<i64>)> = db
                .prepare(
                    "SELECT l.value, l.group_id, l.seq FROM literal l JOIN concept c ON c.id=l.subject_id \
                     JOIN property p ON p.id=l.property_id WHERE c.code=? AND p.code='upc' \
                     ORDER BY coalesce(l.seq,0)",
                )
                .unwrap()
                .query_map([code], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                rows,
                vec![
                    ("0358151155774".to_owned(), 0, Some(0)),
                    ("0358151156771".to_owned(), 0, Some(1)),
                    ("0358151158775".to_owned(), 0, Some(2)),
                    ("0358151157778".to_owned(), 0, Some(3)),
                ],
                "{code}"
            );
        }
        // `expansion_rank` stays NULL so `$expand property=*` follows `lookup_rank`
        // (`synonym` before `description`, matching classic `cs-ndc.js` in both Rust and sqlite-v2 JS).
        let syn_rank: (Option<i64>, Option<i64>) = db
            .query_row(
                "SELECT lookup_rank, expansion_rank FROM property WHERE code='synonym'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let desc_rank: (Option<i64>, Option<i64>) = db
            .query_row(
                "SELECT lookup_rank, expansion_rank FROM property WHERE code='description'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(syn_rank, (Some(2), None));
        assert_eq!(desc_rank, (Some(3), None));
        crate::verify::verify(&dest).unwrap();
    }

    /// A package's own `ndc_exclude_flag` ranks with the package's rows; one inherited from its
    /// product ranks with the product's (cs-ndc.js lists a package's own rows first): the
    /// package's own values again under the internal `package:ndc_exclude_flag`, which the rank
    /// rule reads.
    #[test]
    fn a_package_own_flag_is_kept_apart_from_an_inherited_one() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("ndc_src.db");
        source(&src);
        Connection::open(&src)
            .unwrap()
            .execute_batch(
                "INSERT INTO NDCPackages VALUES (131369, 71545, '58151-155-78', '58151015578', '2026-11-17', 1,
                   '30 TABLET, FILM COATED in 1 BOTTLE (58151-155-78)');
                 INSERT INTO NDCProperties VALUES (71545, 0, 'ndc_exclude_flag', 'D');",
            )
            .unwrap();
        let dest = dir.path().join("ndc.db");
        convert(&src, &dest, None).unwrap();
        let db = open_readonly(&dest).unwrap();
        let rows: Vec<(String, String, String)> = db
            .prepare(
                "SELECT c.code, p.code, l.value FROM literal l JOIN concept c ON c.id=l.subject_id \
                 JOIN property p ON p.id=l.property_id WHERE p.code LIKE '%ndc_exclude_flag' \
                 ORDER BY c.code, p.code",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let row = |c: &str, p: &str, v: &str| (c.to_owned(), p.to_owned(), v.to_owned());
        assert_eq!(
            rows,
            vec![
                row("58151-155", "ndc_exclude_flag", "D"),
                row("58151-155-77", "ndc_exclude_flag", "N"),
                row("58151-155-77", "package:ndc_exclude_flag", "N"),
                row("58151-155-78", "ndc_exclude_flag", "D"),
            ]
        );
        let (internal, lookup): (i64, String) = db
            .query_row(
                "SELECT internal, lookup FROM property WHERE code='package:ndc_exclude_flag'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((internal, lookup.as_str()), (1, "never"));
        let compatibility: Value = serde_json::from_str(
            &db.query_row(
                "SELECT value FROM meta WHERE key='compatibility'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            compatibility["lookupRankWhenConceptHas"],
            json!([{"property": "ndc_exclude_flag", "rank": 23, "when": "package:ndc_exclude_flag"}])
        );
        crate::verify::verify(&dest).unwrap();
    }
}
