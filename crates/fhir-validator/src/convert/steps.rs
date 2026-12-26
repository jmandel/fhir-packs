//! What Java's converters do with definitions of R3 and later that depends on more than one element or on what a text
//! says. The rest is in `resources/conversions.txt`.

use crate::characters::JavaText;
use super::{each, old, resources, table, take_extensions, Release, Writing};
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::temporal::{self, DateTime};
use crate::fhirpath::text::{renew_base64, ParseNumber};
use crate::json::{self, Kind, Node};
use crate::model;
use crate::timezone::TimeZone;
use crate::tree::{self, Primitive};

const DATATYPE: &str = "http://hl7.org/fhir/tools/StructureDefinition/original-datatype";
const CONSENT_TIME: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-Consent.dateTime";

/// Before the table is applied.
pub fn prepare(node: &mut Node, release: Release, writing: &mut Writing) -> Result<(), String> {
    for (_, name, part, class) in HALVES.into_iter().filter(|(c, ..)| release == Release::R5 && node.str_at("resourceType") == Some(*c)).collect::<Vec<_>>() {
        only(node, name, part, class, writing)?;
    }
    if release <= Release::R2B {
        old::prepare(node, release)?;
    }
    match (node.str_at("resourceType"), release) {
        (Some("Conformance"), _) => each_ok(node, "messaging", |m| events(m, release))?,
        (Some("ImplementationGuide"), Release::R2 | Release::R2B | Release::R3) => stu3_guide(node),
        (Some("CapabilityStatement"), Release::R3) => {
            if node.str_at("fhirVersion") == Some("STU3") {
                tree::set_text(node, "fhirVersion", "3.0.2");
            }
            each_ok(node, "messaging", |m| events(m, release))?;
        }
        (Some("Measure"), Release::R3) => {
            // JAVA-BUG(ids-of-stu3-measures): the conversion of the groups and populations of a Measure loses their ids and extensions, as the
            // table says. Right would be to keep them.
            each(node, "group", |g| {
                plain_identifier(g);
                each(g, "stratifier", plain_identifier);
            });
            improvement_notation(node)?;
            contributors(node);
        }
        (Some("ActivityDefinition" | "Library" | "PlanDefinition"), Release::R3) => contributors(node),
        (Some("ActivityDefinition"), Release::R4) => {
            ["observationRequirement", "observationResultRequirement", "specimenRequirement"].iter().for_each(|n| whole_references(node, n));
        }
        (Some("StructureMap"), Release::R3 | Release::R4 | Release::R4B) => each(node, "group", |g| {
            no_type_mode(g, release);
            if release == Release::R4 {
                each(g, "rule", contexts);
            }
        }),
        (Some("ConceptMap"), Release::R3 | Release::R4 | Release::R4B) => each(node, "group", |g| {
            state_version(g, "source", "sourceVersion", release);
            state_version(g, "target", "targetVersion", release);
        }),
        (Some("Questionnaire"), Release::R3) => each(node, "item", stu3_item),
        (Some("ExpansionProfile"), Release::R3) => expansion_profile(node)?,
        (Some("Consent"), Release::R4 | Release::R4B) => {
            if let Some(provision) = tree::get_mut(node, "provision") {
                classes(provision, release);
                let expected = opposite(provision.str_at("type"));
                each(provision, "provision", |p| nested_provision(p, expected, release));
            }
            return day_of_consent(node, release);
        }
        (Some("Condition"), Release::R3 | Release::R4 | Release::R4B) => return evidence(node, release),
        (Some("AllergyIntolerance"), Release::R3) => second_recorder(node),
        (Some("AuditEvent"), Release::R3) => {
            each(node, "agent", |a| {
                if tree::has(a, "userId") {
                    tree::get_mut(a, "reference").into_iter().for_each(|r| tree::remove_element(r, "identifier"));
                }
            });
            each(node, "entity", |e| {
                if tree::has(e, "reference") {
                    tree::remove(e, "identifier");
                }
                each(e, "detail", |d| plain_bytes(d, "value"));
            });
        }
        (Some("AuditEvent"), Release::R4B) => last_type(node),
        (Some("Appointment"), Release::R3 | Release::R4B) => check_priority(node, release)?,
        (Some("Composition"), Release::R4) => mark_labels(node),
        (Some("AuditEvent"), Release::R4) => each(node, "agent", address_of_network),
        (Some("AdverseEvent"), Release::R4 | Release::R4B) => each(node, "suspectEntity", |e| other_causes(e, release)),
        (Some("Binary"), Release::R3) => plain_bytes(node, "content"),
        // Java's converter for it does nothing.
        (Some("Consent"), Release::R3) => *node = tree::with(&[("resourceType", tree::string("Consent"))]),
        (Some("DeviceMetric"), Release::R4B) if tree::has(node, "source") => tree::remove_element(node, "parent"),
        (Some("Device"), Release::R4B) => each(node, "property", last_value),
        (Some("DeviceRequest"), Release::R5) => {
            if let Some(code) = tree::get_mut(node, "code").filter(|c| c.get("reference").is_some()) {
                tree::remove(code, "concept");
            }
            either(node, "code", "product")?;
        }
        (Some("Appointment"), Release::R5) => each(node, "recurrenceTemplate", |t| {
            tree::get_mut(t, "monthlyTemplate").into_iter().for_each(|m| {
                plain_code(m, "nthWeekOfMonth", "http://hl7.org/fhir/week-of-month", &["first", "second", "third", "fourth", "last"]);
                plain_code(m, "dayOfWeek", "http://hl7.org/fhir/days-of-week", &["mon", "tue", "wed", "thu", "fri", "sat", "sun"]);
            });
        }),
        (Some("MeasureReport"), Release::R5) => scored_groups(node),
        (Some("NutritionOrder"), Release::R5) => {
            if let Some(formula) = tree::get_mut(node, "enteralFormula") {
                delivery_device(formula)?;
            }
        }
        (Some("ObservationDefinition"), Release::R4 | Release::R4B) => permitted_units(node),
        (Some("ServiceRequest"), Release::R5) => {
            let mut result = Ok(());
            each(node, "orderDetail", |d| result = std::mem::replace(&mut result, Ok(())).and_then(|()| either(d, "parameterFocus", "parameterFocus")));
            result?;
        }
        (Some("Substance"), Release::R3 | Release::R4B) => last_amounts(node),
        (Some("CarePlan"), Release::R3) if !node.list("author").is_empty() => tree::list_mut(node, "author").truncate(1),
        (Some("Observation"), Release::R3) => related(node)?,
        (Some("Organization"), Release::R3 | Release::R4 | Release::R4B) => own_contacts(node, release),
        (Some("Patient"), Release::R3) => animal(node),
        (Some("Coverage"), Release::R4) => payers(node),
        (Some("BodyStructure"), Release::R4) => included_structure(node),
        (Some("Media"), Release::R4) => media(node),
        (Some("TestReport"), Release::R4) => {
            whole_reference(node, "testScript");
        }
        (Some("Medication"), Release::R3) => tree::get_mut(node, "package").into_iter().for_each(|p| {
            if !p.list("batch").is_empty() {
                tree::list_mut(p, "batch").truncate(1);
            }
        }),
        // Java sets it once for each entry of `education`.
        (Some("Immunization"), Release::R4B) if node.list("education").is_empty() => tree::remove_element(node, "fundingSource"),
        (Some("Device"), Release::R4) => {
            whole_reference(node, "definition");
            single_values(node);
        }
        (Some("Device"), Release::R5) => {
            let address = node.get("definition").and_then(|d| d.get("reference")?.get("reference")).cloned();
            tree::remove(node, "definition");
            address.into_iter().for_each(|a| tree::set(node, "definition", a));
        }
        (Some("Composition"), Release::R5) => each(node, "relatesTo", |r| {
            let names = ["document", "resourceReference", "resource", "citation"];
            let first = names.iter().position(|n| tree::has(r, n)).unwrap_or(names.len());
            names.iter().skip(first + 1).for_each(|n| tree::remove_element(r, n));
        }),
        (Some("Communication"), Release::R3) if tree::has(node, "notDone") => tree::remove_element(node, "status"),
        (Some("ImagingStudy"), Release::R3) => imaging_study(node)?,
        (Some("TerminologyCapabilities"), Release::R4) => closure(node),
        (Some("DeviceDefinition"), Release::R4) => device(node),
        (Some("DeviceDefinition"), Release::R4B) => {
            plain_languages(node);
            each(node, "property", last_value);
        }
        (Some("Evidence"), Release::R4B) => {
            each(node, "relatedArtifact", single_target);
            each(node, "variableDefinition", variable_role);
        }
        (Some("StructureDefinition"), Release::R4) => ["snapshot", "differential"].iter().for_each(|n| {
            tree::get_mut(node, n).into_iter().for_each(|v| each(v, "element", lost_values));
        }),
        (Some("ValueSet"), Release::R5) => scope(node),
        (Some("GraphDefinition"), Release::R4) => graph(node),
        (Some("TestScript"), Release::R4) => {
            whole_references(node, "profile");
            test_systems(node);
        }
        (Some("DeviceDefinition"), Release::R5) => {
            output_languages(node);
            let codes = tree::primitives(node, "productionIdentifierInUDI");
            if codes.len() > 1 && codes.iter().any(|c| c.value.is_none() && c.extra.as_ref().is_some_and(|e| !tree::is_empty(e))) {
                let class = "org.hl7.fhir.r5.model.DeviceDefinition$DeviceProductionIdentifierInUDI";
                return Err(format!("Cannot invoke \"{class}.getSystem()\" because \"code\" is null"));
            }
        }
        (Some("TestScript"), Release::R3) if origins(node).iter().any(|o| o.value.is_none()) => {
            let value = "org.hl7.fhir.dstu3.model.IntegerType.getValue()";
            return Err(format!("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"{value}\" is null"));
        }
        (Some("TestScript"), Release::R3 | Release::R5) => ["origin", "destination"].iter().for_each(|n| {
            let url = format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-TestScript.{n}");
            let parts = [("index", "valueInteger"), ("profile", "valueCoding"), ("url", "valueUrl")];
            in_extensions(node, n, &url, &parts);
        }),
        _ => {}
    }
    Ok(())
}

/// As `each`, up to the first that fails.
pub(super) fn each_ok(node: &mut Node, name: &str, f: impl FnMut(&mut Node) -> Result<(), String>) -> Result<(), String> {
    if node.get(name).is_some() { tree::list_mut(node, name).iter_mut().try_for_each(f) } else { Ok(()) }
}

/// The numbers of the origins that the capabilities of a test need.
fn origins(script: &Node) -> Vec<Primitive> {
    let capabilities = script.get("metadata").map_or(&[][..], |m| m.list("capability"));
    capabilities.iter().flat_map(|c| tree::primitives(c, "origin")).collect()
}

/// Java reads bytes and writes them anew.
fn plain_bytes(node: &mut Node, name: &str) {
    if let Some(text) = node.str_at(name).map(|t| t.split_ascii_whitespace().collect::<String>()) {
        tree::set_text(node, name, &text);
    }
}

/// The events of messaging are extensions, which have all parts but these three even if there is nothing in them.
fn events(messaging: &mut Node, release: Release) -> Result<(), String> {
    const EVENT: &str = "http://hl7.org/fhir/1.0/StructureDefinition/extension-Conformance.messaging.event";
    const PARTS: [(&str, &str); 7] = [
        ("code", "valueCoding"), ("category", "valueCode"), ("mode", "valueCode"), ("focus", "valueString"), ("request", "valueReference"),
        ("response", "valueReference"), ("documentation", "valueString"),
    ];
    // The release and what it calls the parts of the definition.
    let (model, definition, mode) = match release {
        Release::R2 => ("dstu2", "Conformance", "ConformanceEventMode"),
        Release::R2B => ("dstu2016may", "Conformance", "ConformanceEventMode"),
        _ => ("dstu3", "CapabilityStatement", "EventCapabilityMode"),
    };
    for event in tree::remove(messaging, "event").as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        let lacks = |name: &str, class: &str| {
            let of = format!("org.hl7.fhir.{model}.model.{definition}$");
            let get = format!("get{}{}", name[..1].to_uppercase(), &name[1..]);
            Err(format!("Cannot invoke \"{of}{class}.toCode()\" because the return value of \"{of}{definition}MessagingEventComponent.{get}()\" is null"))
        };
        if tree::has(event, "category") && event.get("category").is_none() {
            return lacks("category", "MessageSignificanceCategory");
        }
        if event.get("mode").is_none() {
            return lacks("mode", mode);
        }
        let mut extension = tree::with(&[("url", tree::string(EVENT))]);
        for (part, kind) in PARTS {
            let has = tree::has(event, part) && (part != "documentation" || event.get(part).is_some());
            if !has && matches!(part, "category" | "documentation") {
                continue;
            }
            let mut made = tree::with(&[("url", tree::string(part))]);
            let value = event.get(part).filter(|v| !tree::is_empty(v)).cloned();
            match event.get(&format!("_{part}")).filter(|e| value.is_none() && !tree::is_empty(e)) {
                // Without a value this one keeps its extensions, but as those of a code.
                Some(extra) => tree::set(&mut made, "_valueCode", extra.clone()),
                None => value.into_iter().for_each(|v| tree::set(&mut made, kind, v)),
            }
            tree::add_extension(&mut extension, made);
        }
        tree::add_extension(messaging, extension);
    }
    Ok(())
}

/// Codes of a system that are plain codes now. Others are lost.
fn plain_code(node: &mut Node, name: &str, system: &str, known: &[&str]) {
    let Some(coding) = tree::remove(node, name) else { return };
    let code = coding.str_at("code").filter(|c| coding.str_at("system") == Some(system) && known.contains(c));
    code.into_iter().for_each(|c| tree::set_text(node, name, c));
    let mut extra = tree::object();
    copy_own(&coding, &mut extra);
    if !tree::is_empty(&extra) {
        tree::set(node, &format!("_{name}"), extra);
    }
}

/// Each subtype replaces the type.
fn last_type(node: &mut Node) {
    if let Some(last) = node.list("subtype").last().cloned() {
        tree::remove(node, "type");
        tree::set(node, "subtype", tree::array(vec![last]));
    }
}

/// There is one cause now.
fn other_causes(entity: &mut Node, release: Release) {
    const PARTS: [&str; 4] = ["assessment:CodeableConcept", "productRelatedness:String", "author:Reference", "method:CodeableConcept"];
    if entity.list("causality").len() > 1 {
        let others = tree::list_mut(entity, "causality").split_off(1);
        others.iter().for_each(|o| tree::add_extension(entity, old_element(o, "AdverseEvent.suspectEntity.causality", &PARTS, release)));
    }
}

/// `parts` are the names and the types of the parts.
fn old_element(entry: &Node, path: &str, parts: &[&str], release: Release) -> Node {
    let version = if release == Release::R4 { "4.0" } else { "4.3" };
    let mut extension = tree::with(&[("url", tree::string(&format!("http://hl7.org/fhir/{version}/StructureDefinition/extension-{path}")))]);
    ["id", "extension"].iter().for_each(|n| entry.get(n).into_iter().for_each(|v| tree::set(&mut extension, n, v.clone())));
    for modifier in entry.list("modifierExtension") {
        let kept = tree::with(&[("url", tree::string("modifierExtension")), ("extension", tree::array(vec![modifier.clone()]))]);
        tree::add_extension(&mut extension, kept);
    }
    for (part, kind) in parts.iter().filter_map(|p| p.split_once(':')) {
        let is_choice = parts.iter().filter(|p| p.split(':').next() == Some(part)).count() > 1;
        let name = if is_choice { format!("{part}{kind}") } else { part.to_string() };
        for mut value in tree::primitives(entry, &name) {
            value.extra = value.extra.filter(|e| !tree::is_empty(e));
            let mut e = tree::with(&[("url", tree::string(part))]);
            super::set_primitive(&mut e, &format!("value{kind}"), value);
            tree::add_extension(&mut extension, e);
        }
    }
    extension
}

/// A concept or a reference is a choice of the two now.
fn either(node: &mut Node, name: &str, base: &str) -> Result<(), String> {
    let Some(value) = tree::remove(node, name) else { return Ok(()) };
    if let Some(concept) = value.get("concept") {
        tree::set(node, &format!("{base}CodeableConcept"), concept.clone());
    } else if let Some(mut reference) = value.get("reference").cloned() {
        table::convert_type(&mut reference, "Reference", Release::R5)?;
        tree::set(node, &format!("{base}Reference"), reference);
    }
    Ok(())
}

/// Lists of R5 with a concept or a reference in each entry, and which of the two Java takes, with its class.
const HALVES: [(&str, &str, &str, &str); 2] =
    [("ImagingStudy", "procedure", "reference", "Reference"), ("Provenance", "authorization", "concept", "CodeableConcept")];

/// The only part of the entries of a list that Java reads, if there is one for this element of a resource.
pub fn half(release: Release, class: &str, name: &str) -> Option<&'static str> {
    HALVES.iter().find(|(c, n, ..)| release == Release::R5 && (*c, *n) == (class, name)).map(|(_, _, part, _)| *part)
}

/// Of entries with a concept or a reference, one of the two is what is left. Java has nothing for an entry without it, and
/// cannot write that.
fn only(node: &mut Node, name: &str, part: &str, class: &str, writing: &mut Writing) -> Result<(), String> {
    if node.list(name).is_empty() {
        return Ok(());
    }
    writing.check(|| if node.list(name).iter().any(|v| v.get(part).is_none()) { Err(no_entry(class)) } else { Ok(()) });
    let mut parts: Vec<Node> = node.list(name).iter().map(|v| v.get(part).cloned().unwrap_or_else(tree::object)).collect();
    parts.iter_mut().try_for_each(|p| table::convert_type(p, class, Release::R5))?;
    tree::set(node, name, tree::array(parts));
    Ok(())
}

/// Java sets each of them, and only a concept can be one.
fn delivery_device(formula: &mut Node) -> Result<(), String> {
    let devices = tree::remove(formula, "deliveryDevice");
    for device in devices.as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        match device.get("concept") {
            Some(concept) => tree::set(formula, "deliveryDeviceCodeableConcept", concept.clone()),
            // Java's text: NutritionOrder.getDeliveryDeviceReference, with the type.
            None if device.get("reference").is_some() => return Err("Not the right type for NutritionOrder.enteralFormula.deliveryDevice[x]: Reference".into()),
            None => drop(tree::remove(formula, "deliveryDeviceCodeableConcept")),
        }
    }
    Ok(())
}

/// What was said of the whole report is said of each group.
fn scored_groups(node: &mut Node) {
    for name in ["scoring", "improvementNotation"] {
        if let Some(value) = tree::remove(node, name) {
            each(node, "group", |g| tree::set(g, name, value.clone()));
        }
    }
}

/// The codes of the unit are a list now. In R4 what else it says is kept.
fn permitted_units(node: &mut Node) {
    let Some(details) = tree::get_mut(node, "quantitativeDetails") else { return };
    let Some(unit) = details.get("unit") else { return };
    let codes = unit.list("coding").to_vec();
    if !["text", "_text", "id", "extension"].iter().any(|n| unit.get(n).is_some()) {
        tree::remove(details, "unit");
    }
    if tree::is_empty(details) {
        tree::remove(node, "quantitativeDetails");
    }
    if !codes.is_empty() {
        tree::set(node, "permittedUnit", tree::array(codes));
    }
}

/// The amount and the end of a later instance replace those before.
fn last_amounts(node: &mut Node) {
    for name in ["expiry", "quantity"] {
        let last = node.list("instance").iter().rposition(|i| tree::has(i, name));
        let mut index = 0;
        each(node, "instance", |i| {
            if Some(index) != last {
                tree::remove_element(i, name);
            }
            index += 1;
        });
    }
}

/// A substance is one instance now, if there is but one and that says nothing else.
fn substance(node: &mut Node) -> Result<(), String> {
    old_elements(node, "ingredient", &["quantity:Ratio", "substance:CodeableConcept", "substance:Reference"], Release::R4)?;
    if let [only] = node.list("instance") {
        if !["identifier", "id", "extension", "modifierExtension"].iter().any(|n| only.get(n).is_some()) {
            let only = only.clone();
            tree::remove(node, "instance");
            copy(&only, node, &["expiry", "quantity"]);
            return Ok(());
        }
    }
    old_elements(node, "instance", &["identifier:Identifier", "expiry:DateTime", "quantity:Quantity"], Release::R4)
}

/// What is not a unit is in extensions.
fn quantitative_details(node: &mut Node) {
    const PATH: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ObservationDefinition.quantitativeDetails";
    let Some(details) = tree::remove(node, "quantitativeDetails") else { return };
    for (name, kind) in [("customaryUnit", "CodeableConcept"), ("conversionFactor", "Decimal"), ("decimalPrecision", "Integer"), ("unit", "CodeableConcept")] {
        for value in tree::primitives(&details, name) {
            let mut extension = tree::with(&[("url", tree::string(&format!("{PATH}.{name}")))]);
            super::set_primitive(&mut extension, &format!("value{kind}"), value);
            tree::add_extension(node, extension);
        }
    }
}

const SUBSCRIPTION: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-Subscription";
const BACKPORT: &str = "http://hl7.org/fhir/uv/subscriptions-backport/StructureDefinition/backport";

/// The criteria are a topic, or a search that becomes filters. What the filters cannot say is kept.
fn subscription(node: &mut Node) -> Result<(), String> {
    keep_text(node, "error", "error");
    if tree::has(node, "criteria") {
        let criteria = tree::primitives(node, "criteria").into_iter().next().unwrap_or_default();
        let text = criteria.text().ok_or("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"criteria\" is null")?.to_string();
        let (has_topic, has_filters) = (tree::has(node, "topic"), tree::has(node, "filterBy"));
        let mut filters = Vec::new();
        if !text.contains('?') && ["http:", "https:", "urn:"].iter().any(|s| text.starts_with(s)) {
            tree::remove_element(node, "criteria");
            if !has_topic {
                filters = topic(node, criteria);
            }
        } else {
            keep_text(node, "criteria", "criteria");
            filters = decompose(&text);
            if !has_topic {
                tree::set_text(node, "topic", "http://hl7.org/fhir/SubscriptionTopic/everything");
            }
        }
        if !has_filters && !filters.is_empty() {
            tree::set(node, "filterBy", tree::array(filters));
        }
    }
    let Some(mut channel) = tree::remove(node, "channel") else { return Ok(()) };
    channel_parts(node, &mut channel);
    Ok(())
}

/// Moves the values of an element to extensions.
fn keep_text(node: &mut Node, name: &str, path: &str) {
    for value in tree::primitives(node, name) {
        let mut extension = tree::with(&[("url", tree::string(&format!("{SUBSCRIPTION}.{path}")))]);
        super::set_primitive(&mut extension, "valueString", value);
        tree::add_extension(node, extension);
    }
    tree::remove_element(node, name);
}

/// Sets the topic and gives the filters that it has in extensions, which are kept if the filters do not say the same.
fn topic(node: &mut Node, criteria: Primitive) -> Vec<Node> {
    let url = format!("{BACKPORT}-filter-criteria");
    let mut extra = criteria.extra.unwrap_or_else(tree::object);
    let texts: Vec<String> = extra.list("extension").iter().filter(|e| e.str_at("url") == Some(&url)).filter_map(|e| Some(tree::choice(e, "value")?.text()?.to_string())).collect();
    tree::remove_extensions(&mut extra, |u| u == url);
    let filters: Vec<Vec<Node>> = texts.iter().map(|t| decompose(t)).collect();
    if texts.iter().zip(&filters).any(|(t, f)| *t != compose(f)) {
        texts.iter().for_each(|t| tree::add_extension(&mut extra, tree::make_extension(&url, ("valueString", tree::string(t)))));
    }
    super::set_primitive(node, "topic", Primitive { value: criteria.value, extra: Some(extra).filter(|e| !tree::is_empty(e)) });
    filters.concat()
}

const DEFINITIONS: &str = "http://hl7.org/fhir/StructureDefinition/";

fn decompose(criteria: &str) -> Vec<Node> {
    const MODIFIERS: [&str; 16] = [
        "", "missing", "exact", "contains", "not", "text", "in", "not-in", "below", "above", "type", "identifier", "of-type", "code-text", "text-advanced", "iterate",
    ];
    const COMPARATORS: [&str; 9] = ["eq", "ne", "gt", "lt", "ge", "le", "sa", "eb", "ap"];
    let (resource, query) = criteria.split_once('?').unwrap_or(("", criteria));
    let filter = |part: &str| {
        let mut made = tree::object();
        if !resource.is_empty() {
            tree::set_text(&mut made, "resource", &format!("{DEFINITIONS}{resource}"));
        }
        let (mut name, value) = part.split_once('=').map_or((part, None), |(n, v)| (n, Some(v)));
        if let Some((plain, modifier)) = name.split_once(':').filter(|(_, m)| MODIFIERS.contains(m)) {
            name = plain;
            tree::set_text(&mut made, "modifier", modifier);
        }
        tree::set_text(&mut made, "filterParameter", name);
        if let Some(value) = value {
            let compared = COMPARATORS.iter().find_map(|c| Some((*c, value.strip_prefix(c)?))).filter(|(_, v)| v.starts_with(crate::characters::unit::is_digit));
            compared.into_iter().for_each(|(c, _)| tree::set_text(&mut made, "comparator", c));
            tree::set_text(&mut made, "value", compared.map_or(value, |(_, v)| v));
        }
        for name in ["modifier", "filterParameter", "value"] {
            if made.str_at(name) == Some("") {
                tree::remove(&mut made, name);
            }
        }
        made
    };
    query.split('&').filter(|p| !p.is_empty()).map(filter).collect()
}

/// The search that filters say.
fn compose(filters: &[Node]) -> String {
    let resource = filters.first().and_then(|f| f.str_at("resource")).unwrap_or_default();
    let part = |f: &Node| {
        let modifier = f.str_at("modifier").map_or(String::new(), |m| format!(":{m}"));
        let compared = [f.str_at("comparator"), f.str_at("value")].into_iter().flatten().collect::<String>();
        let value = if compared.is_empty() { String::new() } else { format!("={compared}") };
        format!("{}{modifier}{value}", f.str_at("filterParameter").unwrap_or("null"))
    };
    format!("{}?{}", resource.strip_prefix(DEFINITIONS).unwrap_or(resource), filters.iter().map(part).collect::<Vec<_>>().join("&"))
}

/// The channel is part of the subscription now.
fn channel_parts(node: &mut Node, channel: &mut Node) {
    if let Some(kind) = tree::primitives(channel, "type").into_iter().next() {
        let other = kind.extension(&format!("{BACKPORT}-channel-type")).and_then(|e| e.get("valueCoding")).cloned();
        let coding = other.unwrap_or_else(|| {
            let mut coding = tree::with(&[("system", tree::string("http://terminology.hl7.org/CodeSystem/subscription-channel-type"))]);
            super::set_primitive(&mut coding, "code", kind);
            coding
        });
        tree::set(node, "channelType", coding);
    }
    copy(channel, node, &["endpoint"]);
    const PARAMETER: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-Subscription.parameter";
    for header in tree::primitives(channel, "header") {
        let made = match header.extension(PARAMETER) {
            Some(kept) => super::restored::populate(kept, "SubscriptionParameterComponent", true).ok(),
            None if header.extra.is_none() => header.text().and_then(parameter),
            None => None,
        };
        if let Some(parameter) = made {
            tree::list_mut(node, "parameter").push(parameter);
            continue;
        }
        let mut extension = tree::with(&[("url", tree::string(&format!("{SUBSCRIPTION}.channel.header")))]);
        super::set_primitive(&mut extension, "valueString", header);
        tree::add_extension(node, extension);
    }
    let of = |holder: &mut Node, name: &str| {
        let extension = take_extensions(holder, &format!("{BACKPORT}-{name}")).into_iter().next()?;
        tree::choice(&extension, "value").map(|v| Primitive { value: v.value.cloned(), extra: v.extra.cloned() })
    };
    if let Some(mut payload) = tree::primitives(channel, "payload").into_iter().next() {
        let content = payload.extra.as_mut().and_then(|e| of(e, "payload-content"));
        payload.extra = payload.extra.filter(|e| !tree::is_empty(e));
        super::set_primitive(node, "contentType", payload);
        content.into_iter().for_each(|c| super::set_primitive(node, "content", c));
    }
    for (extension, name) in [("heartbeat-period", "heartbeatPeriod"), ("timeout", "timeout"), ("max-count", "maxCount")] {
        of(channel, extension).into_iter().for_each(|v| super::set_primitive(node, name, v));
    }
}

/// The parameter that a header is, if it has the usual form.
fn parameter(header: &str) -> Option<Node> {
    let (name, value) = header.split_once(':').map(|(n, v)| (n.java_trim(), v.java_trim()))?;
    let is_usual = !name.is_empty() && format!("{name}: {value}") == header;
    is_usual.then(|| tree::with(&[("name", tree::string(name)), ("value", tree::string(value))]))
}

/// Java writes the recorder in place of the one who asserted it.
fn second_recorder(node: &mut Node) {
    if tree::has(node, "asserter") {
        match node.get("recorder").cloned() {
            Some(recorder) => tree::set(node, "asserter", recorder),
            None => tree::remove_element(node, "asserter"),
        }
    }
}

/// Only two of the types have elements of their own today.
fn related(node: &mut Node) -> Result<(), String> {
    for (kind, name) in [("has-member", "hasMember"), ("derived-from", "derivedFrom")] {
        let mut targets: Vec<Node> = node.list("related").iter().filter(|r| r.str_at("type") == Some(kind)).filter_map(|r| r.get("target").cloned()).collect();
        targets.iter_mut().try_for_each(|t| table::convert_type(t, "Reference", Release::R3))?;
        if !targets.is_empty() {
            tree::set(node, name, tree::array(targets));
        }
    }
    Ok(())
}

/// After the table was applied.
pub fn finish(node: &mut Node, release: Release) -> Result<(), String> {
    if release <= Release::R2B {
        old::finish(node);
    }
    match (node.str_at("resourceType"), release) {
        (Some("ConceptMap"), r) if r <= Release::R4B => return concept_map(node, release),
        (Some("ActivityDefinition" | "MedicationDispense" | "MedicationRequest"), _) => return dosages(node, "dosageInstruction", release),
        (Some("MedicationStatement"), _) => return dosages(node, "dosage", release),
        (Some("ImplementationGuide"), Release::R4 | Release::R4B) => guide(node),
        (Some("OperationDefinition"), r) if r <= Release::R3 => each(node, "parameter", bound_parameter),
        (Some("TestScript"), Release::R4) => each(node, "testSystem", titled_system),
        (Some("Consent"), Release::R4) => {
            let moments = take_extensions(node, CONSENT_TIME);
            moments.into_iter().for_each(|m| tree::add_extension(node, m));
        }
        // What it is called today, and also under its old name.
        (Some("DocumentReference"), Release::R3 | Release::R5) => {
            let related = node.get("related").cloned();
            related.into_iter().for_each(|r| tree::set(node, "relatesTo", r));
        }
        (Some("Requirements"), Release::R5) => each(node, "statement", derived_statement),
        (Some("Substance"), Release::R4) => return substance(node),
        (Some("Subscription"), Release::R4) => return subscription(node),
        (Some("DocumentReference"), Release::R4) => {
            let context = take_extensions(node, "http://hl7.org/fhir/4.0/StructureDefinition/extension-DocumentReference.context");
            context.into_iter().for_each(|e| tree::add_extension(node, e));
            // What the status of a medium has besides the code is only in the extension for it.
            if tree::has_extension(node, "http://hl7.org/fhir/4.0/StructureDefinition/extension-Media.status") {
                tree::remove(node, "_status");
            }
        }
        (Some("Group"), Release::R4) => {
            // This one is there before those that the element had.
            if let Some(status) = tree::get_mut(node, "_status") {
                let mut all = take_extensions(status, "http://hl7.org/fhir/4.0/StructureDefinition/extension-Group.active");
                all.extend(tree::remove(status, "extension").as_ref().and_then(Node::as_array).unwrap_or(&[]).iter().cloned());
                all.into_iter().for_each(|e| tree::add_extension(status, e));
            }
        }
        (Some("Composition"), Release::R4) => {
            let names = super::restored::Restored::read("5.0 target").collect::<Vec<_>>();
            for artifact in node.get("relatesTo").is_some().then(|| tree::list_mut(node, "relatesTo")).into_iter().flatten() {
                super::restored::restore(artifact, "Composition", "relatesTo", "CompositionRelatesToComponent", &names, true)?;
            }
        }
        (Some("BiologicallyDerivedProduct"), Release::R4) => tree::get_mut(node, "collection").into_iter().for_each(source_of_product),
        (Some("ObservationDefinition"), Release::R4) => quantitative_details(node),
        (Some("EvidenceVariable"), Release::R4) => return old_elements(node, "characteristic", &CHARACTERISTIC, release),
        _ => {}
    }
    Ok(())
}

/// The parts of elements that there are not any more, in the order of their release.
const CHARACTERISTIC: [&str; 15] = [
    "description:String", "definition:Reference", "definition:Canonical", "definition:CodeableConcept", "definition:Expression", "definition:DataRequirement",
    "definition:TriggerDefinition", "usageContext:UsageContext", "exclude:Boolean", "participantEffective:DateTime", "participantEffective:Period",
    "participantEffective:Duration", "participantEffective:Timing", "timeFromStart:Duration", "groupMeasure:Code",
];

/// Java keeps an element that has no successor in an extension, with one in it for each part.
fn old_elements(node: &mut Node, name: &str, parts: &[&str], release: Release) -> Result<(), String> {
    let path = format!("{}.{name}", node.str_at("resourceType").unwrap_or_default());
    for entry in tree::remove(node, name).as_ref().and_then(Node::as_array).unwrap_or(&[]).iter().filter(|e| !tree::is_empty(e)) {
        let mut extension = old_element(entry, &path, parts, release);
        table::convert_extensions(&mut extension, release)?;
        tree::add_extension(node, extension);
    }
    Ok(())
}

/// Java reads some values and writes them anew: the bytes of a text in base 64, and in R3 the numbers.
/// `name` is that of the element, and empty for the resource.
pub fn values(node: &mut Node, release: Release, name: &str) {
    match &mut node.kind {
        Kind::Array(a) => a.items.iter_mut().for_each(|n| values(n, release, name)),
        // The text of an integer goes on as it is, a decimal is written anew.
        Kind::Number(n) if release <= Release::R3 && (name == "value" || name.ends_with("Decimal") || n.contains(['.', 'e', 'E'])) => {
            rewrite(n, BigDecimal::to_plain_string);
        }
        Kind::Object(o) => {
            // The id of an element is a mere text. From R4B on it makes a difference if it is all that an element of a
            // definition has: Java then converts the list that the element is in, and one without anything is left in it.
            let is_all = name == "element" && release > Release::R4 && o.props.iter().all(|p| p.name == "_id");
            if !name.is_empty() && !is_all {
                o.props.retain(|p| p.name != "_id");
            }
            match release {
                Release::R3 => {
                    // Of an id in an extension that has no value nothing is taken.
                    let has_id = o.get("valueId").is_some();
                    o.props.retain(|p| has_id || p.name != "_valueId");
                }
                Release::R4B => amounts(o),
                _ => {}
            }
            if release <= Release::R2B {
                // A name had a list of these, of which Java keeps the last.
                o.props.iter_mut().filter(|p| matches!(p.name.as_str(), "family" | "_family")).for_each(|p| {
                    if let Kind::Array(a) = &mut p.value.kind {
                        p.value = a.items.pop().unwrap_or_else(tree::null);
                    }
                });
            }
            let is_binary_resource = o.get("resourceType").and_then(Node::as_str) == Some("Binary");
            for p in &mut o.props {
                if let Kind::String(s) = &mut p.value.kind {
                    let is_binary = match p.name.as_str() {
                        // The data of a series of samples is a text.
                        "data" => !name.ends_with("SampledData"),
                        "blob" | "hash" | "query" | "carrierAIDC" => true,
                        "content" => is_binary_resource,
                        "value" => release == Release::R3 && name == "detail",
                        n => n.ends_with("Base64Binary"),
                    };
                    if is_binary {
                        *s = renew_base64(s);
                    }
                } else if p.name != "contained" {
                    values(&mut p.value, release, &p.name);
                }
            }
            // An object that had nothing but such an id is no object, and bytes of which nothing is left are none.
            o.props.retain(|p| p.value.as_str() != Some("") && (p.name.starts_with('_') || p.value.as_object().is_none_or(|o| !o.props.is_empty())));
        }
        _ => {}
    }
    // Java sets the address in the document, and then the document.
    if release != Release::R4 && ["url", "_url"].iter().any(|n| node.get(n).is_some()) && node.get("document").is_some_and(|d| d.as_object().is_some() && !tree::is_empty(d)) {
        tree::remove_element(node, "url");
    }
    if release <= Release::R3 {
        tree::remove(node, "_event");
        each(node, "codeFilter", filter_concepts);
    }
}

/// Of a concept in a filter Java takes the first code.
fn filter_concepts(filter: &mut Node) {
    let concepts = tree::remove(filter, "valueCodeableConcept");
    for concept in concepts.as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        let mut code = tree::object();
        copy_own(concept, &mut code);
        if let Some(coding) = concept.list("coding").first() {
            copy(coding, &mut code, &["system", "version", "code", "display", "userSelected"]);
        }
        tree::list_mut(filter, "valueCoding").push(code);
    }
}

/// What a product is from is a patient, unless the address names an organization.
fn source_of_product(collection: &mut Node) {
    let is_organization = |source: &Node| source.str_at("reference").is_some_and(|r| r.contains("Organization/"));
    if let Some(source) = collection.get("sourceOrganization").filter(|s| !is_organization(s)).cloned() {
        tree::remove(collection, "sourceOrganization");
        tree::set(collection, "sourcePatient", source);
    }
}

/// Java loads a definition with entries in which there is nothing, but stops at some of them when it writes it.
pub fn check_entries(node: &Node, release: Release) -> Result<(), String> {
    table::check_entries(node, release)?;
    match node.str_at("resourceType") {
        Some(class @ ("Evidence" | "EvidenceVariable")) if (release == Release::R4 || (release == Release::R4B && class != "Evidence")) && node.list("note").iter().any(tree::is_empty) => Err(no_entry("Annotation")),
        Some("ImagingStudy") if release == Release::R3 && node.list("procedureReference").first().is_some_and(tree::is_empty) => Err(no_entry("Reference")),
        _ => Ok(()),
    }
}

/// The same for the ways in which types are aggregated in STU3, of which Java adds the last one without comparing it.
pub fn check_aggregations(node: &Node) -> Result<(), String> {
    let elements = ["snapshot", "differential"].iter().filter_map(|n| node.get(n)).flat_map(|v| v.list("element"));
    let has_none = |t: &Node| {
        let all = tree::primitives(t, "aggregation");
        // Java stops at an earlier one while it converts.
        all.iter().position(|a| a.text().is_none()).is_some_and(|i| i + 1 == all.len() && !table::is_nothing(&all[i]))
    };
    if elements.flat_map(|e| e.list("type")).any(has_none) { Err(no_entry("Enumeration")) } else { Ok(()) }
}

/// The same for the lists of codes in what a definition has become.
pub fn check_codes(node: &mut Node, release: Release) -> Result<(), String> {
    let class = node.str_at("resourceType").unwrap_or_default().to_string();
    let is_nothing = |p: Primitive| p.value.is_none_or(|v| v.as_str() == Some("")) && p.extra.as_ref().is_none_or(tree::is_empty);
    let mut has_empty = false;
    model::each_code_list(node, &class, &mut |holder, name| {
        // These were plain texts in R4B, and those Java reads by themselves.
        let is_plain = name == "patchFormat" && matches!(release, Release::R4 | Release::R4B) || name == "daysOfWeek" && release == Release::R4;
        has_empty |= !is_plain && tree::primitives(holder, name).into_iter().any(is_nothing);
    });
    if has_empty { Err(no_entry("Enumeration")) } else { Ok(()) }
}

pub fn no_flag(model: &str) -> String {
    let value = format!("org.hl7.fhir.{model}.model.BooleanType.getValue()");
    format!("Cannot invoke \"java.lang.Boolean.booleanValue()\" because the return value of \"{value}\" is null")
}

pub(super) fn no_entry(class: &str) -> String {
    format!("Cannot invoke \"org.hl7.fhir.model.core.{class}.setModelContext(org.hl7.fhir.model.IModelContext)\" because \"i\" is null")
}

/// A number as Java writes it.
fn rewrite(number: &mut String, text: fn(&BigDecimal) -> String) {
    if let Some(n) = BigDecimal::parse(number) {
        *number = text(&n);
    }
}

/// The numbers of the special kinds of quantity, and those that become quantities, are written anew in R4B.
fn amounts(node: &mut json::Object) {
    if let Some(Kind::Array(a)) = node.get_mut("adjudication").map(|v| &mut v.kind) {
        for value in a.items.iter_mut().filter_map(|a| tree::get_mut(a, "value")) {
            if let Kind::Number(n) = &mut value.kind {
                rewrite(n, BigDecimal::to_string);
            }
        }
    }
    const KINDS: [&str; 4] = ["Age", "Count", "Distance", "Duration"];
    const DURATIONS: [&str; 9] = [
        "length", "duration", "dispenseInterval", "retentionTime", "maxDuration", "maxTreatmentPeriod", "due", "studyEffectiveTimeFromStart", "participantEffectiveTimeFromStart",
    ];
    // That of lenses, which name a product, is another quantity.
    let is_lens = node.get("product").is_some();
    for p in node.props.iter_mut().filter(|p| KINDS.iter().any(|k| p.name.ends_with(k)) || !is_lens && DURATIONS.contains(&&*p.name)) {
        if let Some(Kind::Number(n)) = tree::get_mut(&mut p.value, "value").map(|v| &mut v.kind) {
            rewrite(n, BigDecimal::to_string);
        }
    }
}

/// A time of an event in R3 as Java writes it: to the second, as the clocks of its time zone show it.
pub fn event_in(text: &str, zone: TimeZone) -> Option<String> {
    let moment = DateTime::parse(temporal::Kind::DateTime, text, zone).ok()?;
    Some(moment.text_in(zone))
}

/// What a converted resource of R3 has by the time zone: the events of a Timing and the day of a document. A definition can be
/// shared by contexts with several zones, so the conversion leaves both as they are, and who needs them calls this.
pub fn moments_in(node: &mut Node, zone: TimeZone) {
    let is_document = node.str_at("resourceType") == Some("DocumentReference");
    match &mut node.kind {
        Kind::Array(a) => a.items.iter_mut().for_each(|n| moments_in(n, zone)),
        Kind::Object(o) => {
            for p in &mut o.props {
                moments_in(&mut p.value, zone);
                let kept = match &*p.name {
                    "event" => usize::MAX,
                    "date" if is_document => "2020-01-01".len(),
                    _ => continue,
                };
                for item in texts(&mut p.value) {
                    let text = item.as_str().and_then(|t| event_in(t, zone));
                    text.into_iter().for_each(|t| *item = tree::string(&t[..kept.min(t.len())]));
                }
            }
        }
        _ => {}
    }
}

/// The texts in a value, which may be a list.
fn texts(value: &mut Node) -> Vec<&mut Node> {
    match value.kind {
        Kind::Array(ref mut a) => a.items.iter_mut().filter(|i| i.as_str().is_some()).collect(),
        Kind::String(_) => vec![value],
        _ => vec![],
    }
}

/// Moves the entries of an element to extensions, with one in them for each part.
fn in_extensions(node: &mut Node, name: &str, url: &str, parts: &[(&str, &str)]) {
    for entry in node.list(name).to_vec() {
        let mut extension = tree::with(&[("url", tree::string(url))]);
        add_parts(&entry, &mut extension, parts);
        tree::add_extension(node, extension);
    }
    tree::remove_element(node, name);
}

fn add_parts(entry: &Node, extension: &mut Node, parts: &[(&str, &str)]) {
    for (part, kind) in parts {
        for value in tree::primitives(entry, part) {
            let mut e = tree::with(&[("url", tree::string(part))]);
            super::set_primitive(&mut e, kind, value);
            tree::add_extension(extension, e);
        }
    }
}

/// A reference that is an address now. What an address cannot have is kept with the whole reference in an extension.
fn whole_references(node: &mut Node, name: &str) {
    const DISPLAY: &str = "http://hl7.org/fhir/StructureDefinition/display";
    if node.list(name).is_empty() {
        return;
    }
    let path = format!("{}.{name}", node.str_at("resourceType").unwrap_or_default());
    let made = node.list(name).iter().map(|reference| {
        let mut extra = tree::object();
        for own in ["id", "extension"] {
            reference.get(own).into_iter().for_each(|v| tree::set(&mut extra, own, v.clone()));
        }
        if let Some(display) = reference.str_at("display") {
            tree::add_extension(&mut extra, tree::make_extension(DISPLAY, ("valueString", tree::string(display))));
        }
        if ["type", "_type", "identifier", "_reference", "_display"].iter().any(|n| reference.get(n).is_some()) {
            let url = format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-{path}");
            tree::add_extension(&mut extra, tree::make_extension(&url, ("valueReference", reference.clone())));
        }
        Primitive { value: reference.get("reference").cloned(), extra: Some(extra).filter(|e| !tree::is_empty(e)) }
    });
    let made = made.collect();
    tree::set_primitives(node, name, made);
}

fn whole_reference(node: &mut Node, name: &str) {
    if let Some(reference) = tree::remove(node, name) {
        tree::set(node, name, tree::array(vec![reference]));
        whole_references(node, name);
        single(node, name);
    }
}

/// The code for whether the images can be had is the status, and the address of the study is an identifier.
fn imaging_study(node: &mut Node) -> Result<(), String> {
    let status = match node.str_at("availability") {
        Some("ONLINE" | "NEARLINE") => "available",
        Some("OFFLINE") => "registered",
        Some("UNAVAILABLE") => "cancelled",
        _ if tree::has(node, "availability") => {
            let call = "org.hl7.fhir.dstu3.model.ImagingStudy$InstanceAvailability.ordinal()";
            return Err(format!("Cannot invoke \"{call}\" because \"availability\" is null"));
        }
        _ => "unknown",
    };
    tree::remove_element(node, "availability");
    tree::set_text(node, "status", status);
    if tree::has(node, "uid") {
        let mut identifier = tree::with(&[("system", tree::string("urn:dicom:uid"))]);
        node.get("uid").into_iter().for_each(|uid| tree::set(&mut identifier, "value", uid.clone()));
        tree::remove_element(node, "uid");
        tree::list_mut(node, "identifier").insert(0, identifier);
    }
    Ok(())
}

/// Who contributed has a list for each role. In a measure Java takes one without contacts as an author, and the contacts
/// of others have the name of the contributor.
fn contributors(node: &mut Node) {
    const ROLES: [&str; 4] = ["author", "editor", "reviewer", "endorser"];
    let is_measure = node.str_at("resourceType") == Some("Measure");
    for contributor in node.list("contributor").to_vec() {
        let Some(role) = contributor.str_at("type").filter(|r| ROLES.contains(r)) else { continue };
        let name = contributor.str_at("name").map(tree::string);
        for contact in contributor.list("contact") {
            let mut contact = contact.clone();
            if is_measure && role != "author" {
                // The extensions of a name stay when it is set.
                match &name {
                    Some(name) => tree::set(&mut contact, "name", name.clone()),
                    None => tree::remove_element(&mut contact, "name"),
                }
            }
            tree::list_mut(node, role).push(contact);
        }
        if is_measure && contributor.list("contact").is_empty() {
            let named = name.map_or_else(tree::object, |n| tree::with(&[("name", n)]));
            tree::list_mut(node, "author").push(named);
        }
    }
    tree::remove_element(node, "contributor");
}

/// The converter has nothing for the priority of an appointment, not even a place for its extensions.
fn check_priority(node: &Node, release: Release) -> Result<(), String> {
    let Some(extra) = node.get("_priority").filter(|e| node.get("priority").is_some() && !tree::is_empty(e)) else { return Ok(()) };
    let model = if release == Release::R3 { "r5.model" } else { "model.core" };
    let call = if extra.get("id").is_some() { "setId(String)".to_string() } else { format!("addExtension(org.hl7.fhir.{model}.Extension)") };
    Err(format!("Cannot invoke \"org.hl7.fhir.{model}.Element.{call}\" because \"tgt\" is null"))
}

/// The confidentiality is a label now. If there was none, Java marks the labels that could be taken for it.
fn mark_labels(composition: &mut Node) {
    const ONLY: &str = "http://hl7.org/fhir/tools/StructureDefinition/conversion-security-label-only";
    let has_own = tree::has(composition, "confidentiality");
    let Some(meta) = tree::get_mut(composition, "meta").filter(|_| !has_own) else { return };
    each(meta, "security", |label| {
        let is_known = label.str_at("system").is_none_or(|s| s == "http://terminology.hl7.org/CodeSystem/v3-Confidentiality");
        if is_known && label.str_at("code").is_some_and(|c| ["U", "L", "M", "N", "R", "V"].contains(&c)) {
            tree::add_extension(label, tree::make_extension(ONLY, ("valueBoolean", tree::boolean(true))));
        }
    });
}

/// The address in a network of type 5 is an URI, and says so by its name alone.
fn address_of_network(agent: &mut Node) {
    let Some(network) = tree::get_mut(agent, "network") else { return };
    if network.str_at("type") == Some("5") && tree::has(network, "address") {
        tree::remove_element(network, "type");
        let moved = ["address", "_address"].map(|n| tree::remove(network, n));
        for (name, value) in ["networkUri", "_networkUri"].into_iter().zip(moved) {
            value.into_iter().for_each(|v| tree::set(agent, name, v));
        }
    }
}

/// What a device does not have any more is in extensions, before those that it had.
fn device(node: &mut Node) {
    const PATH: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-DeviceDefinition";
    const CAPABILITY: [(&str, &str); 2] = [("type", "valueCodeableConcept"), ("description", "valueCodeableConcept")];
    const CHARACTERISTICS: [(&str, &str); 11] = [
        ("height", "valueQuantity"), ("width", "valueQuantity"), ("depth", "valueQuantity"), ("weight", "valueQuantity"),
        ("nominalVolume", "valueQuantity"), ("externalDiameter", "valueQuantity"), ("shape", "valueString"), ("color", "valueString"),
        ("imprint", "valueString"), ("image", "valueAttachment"), ("scoring", "valueCodeableConcept"),
    ];
    let mut own = tree::remove(node, "extension").and_then(|e| e.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
    for (name, kind) in [
        ("capability", ""), ("onlineInformation", "valueUri"), ("parentDevice", "valueReference"), ("physicalCharacteristics", ""), ("quantity", "valueQuantity"),
    ] {
        for value in tree::primitives(node, name).into_iter().filter(|v| !table::is_nothing(v)) {
            let mut extension = tree::with(&[("url", tree::string(&format!("{PATH}.{name}")))]);
            let Some(entry) = value.value.as_ref().filter(|_| kind.is_empty()) else {
                super::set_primitive(&mut extension, kind, value);
                tree::add_extension(node, extension);
                continue;
            };
            let own: &[&str] = if name == "capability" { &["id", "extension"] } else { &["id"] };
            own.iter().for_each(|n| entry.get(n).into_iter().for_each(|v| tree::set(&mut extension, n, v.clone())));
            for modifier in entry.list("modifierExtension") {
                let kept = tree::with(&[("url", tree::string("modifierExtension")), ("extension", tree::array(vec![modifier.clone()]))]);
                tree::add_extension(&mut extension, kept);
            }
            add_parts(entry, &mut extension, if name == "capability" { &CAPABILITY } else { &CHARACTERISTICS });
            if name == "physicalCharacteristics" {
                let kind = ("valueCode", tree::string("ProdCharacteristic"));
                tree::add_extension(&mut extension, tree::make_extension(DATATYPE, kind));
            }
            tree::add_extension(node, extension);
        }
        tree::remove_element(node, name);
    }
    let maker = tree::primitives(node, "manufacturerString").into_iter().next();
    if let Some(maker) = maker {
        let mut extension = tree::with(&[("url", tree::string(&format!("{PATH}.manufacturer")))]);
        super::set_primitive(&mut extension, "valueString", maker);
        own.push(extension);
        tree::remove_element(node, "manufacturerString");
    }
    languages(node, &mut own, &format!("{PATH}.languageCode"));
    own.into_iter().for_each(|e| tree::add_extension(node, e));
    single_values(node);
}

/// A language is a code now, if the concept says nothing else.
fn languages(node: &mut Node, extensions: &mut Vec<Node>, url: &str) {
    for concept in tree::remove(node, "languageCode").and_then(|l| l.as_array().map(<[Node]>::to_vec)).unwrap_or_default() {
        let code = concept.list("coding").first().and_then(|c| c.str_at("code")).map(tree::string);
        let system = ("system", tree::string("urn:ietf:bcp:47"));
        let plain = code.clone().map(|c| tree::with(&[("coding", tree::array(vec![tree::with(&[system, ("code", c)])]))]));
        if plain.is_some_and(|p| tree::same(&p, &concept)) {
            tree::list_mut(node, "outputLanguage").extend(code);
        } else {
            extensions.push(tree::make_extension(url, ("valueCodeableConcept", concept)));
        }
    }
}

/// A property has one value now. Java sets each of them, so the last stays.
fn last_value(property: &mut Node) {
    if property.list("valueQuantity").len() + property.list("valueCode").len() < 2 {
        return;
    }
    let last = ["valueCode", "valueQuantity"].iter().find_map(|n| Some((*n, property.list(n).last()?.clone())));
    ["valueQuantity", "valueCode"].iter().for_each(|n| drop(tree::remove(property, n)));
    last.into_iter().for_each(|(name, value)| tree::set(property, name, tree::array(vec![value])));
}

/// Of what an artifact can be, one is the target now.
fn single_target(artifact: &mut Node) {
    const REFERENCE: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-RelatedArtifact.resourceReference";
    let names = ["document", "", "resource", "url", "citation"];
    let has = |n: &&str| if n.is_empty() { tree::has_extension(artifact, REFERENCE) } else { tree::has(artifact, n) };
    if let Some(i) = names.iter().position(|n| has(&n)) {
        names[i + 1..].iter().filter(|n| !n.is_empty()).for_each(|n| tree::remove_element(artifact, n));
    }
}

fn plain_languages(node: &mut Node) {
    for concept in node.list("languageCode").to_vec() {
        let coding = concept.list("coding").iter().find(|c| c.str_at("system") == Some("urn:ietf:bcp:47") && c.str_at("code").is_some());
        if let Some(coding) = coding {
            let extra = ["id", "extension"].iter().filter_map(|n| Some((*n, concept.get(n)?.clone()))).collect::<Vec<_>>();
            let mut all = tree::primitives(node, "outputLanguage");
            all.push(Primitive { value: coding.get("code").cloned(), extra: Some(tree::with(&extra)).filter(|e| !tree::is_empty(e)) });
            tree::set_primitives(node, "outputLanguage", all);
        }
    }
    tree::remove_element(node, "languageCode");
}

/// Values of a type that there is not any more are in extensions.
fn lost_values(element: &mut Node) {
    for (name, path) in [("defaultValue", "ElementDefinition.defaultValue"), ("fixed", "ElementDefinition.fixed"), ("pattern", "ElementDefinition.pattern")] {
        lost_value(element, name, path);
    }
    each(element, "example", |e| lost_value(e, "value", "ElementDefinition.example.value"));
}

// No text: types that there are not any more, with their elements and the types of these.
const LOST: [(&str, &str); 5] = [
    ("Contributor", "type:Code name:String contact:ContactDetail"),
    ("MarketingStatus", "country:CodeableConcept jurisdiction:CodeableConcept status:CodeableConcept dateRange:Period restoreDate:DateTime"),
    ("Population", "age: gender:CodeableConcept race:CodeableConcept physiologicalCondition:CodeableConcept"),
    (
        "ProdCharacteristic",
        "height:Quantity width:Quantity depth:Quantity weight:Quantity nominalVolume:Quantity externalDiameter:Quantity shape:String color:String \
         imprint:String image:Attachment scoring:CodeableConcept",
    ),
    ("SubstanceAmount", "amount: amountType:CodeableConcept amountText:String"),
];

pub fn lost_value(node: &mut Node, name: &str, path: &str) {
    // Nearly no element has one, and this is asked for each.
    let of = |p: &crate::json::Property| p.name.strip_prefix(name).and_then(|kind| LOST.iter().find(|(k, _)| *k == kind));
    let Some((kind, elements)) = node.as_object().and_then(|o| o.props.iter().find_map(of)) else { return };
    let Some(value) = tree::remove(node, &format!("{name}{kind}")) else { return };
    let url = format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-{path}");
    let mut extension = tree::with(&[("url", tree::string(&url))]);
    // Only of this one Java keeps the extensions.
    let own = if *kind == "Contributor" { &["id", "extension"][..] } else { &["id"] };
    own.iter().for_each(|n| value.get(n).into_iter().for_each(|v| tree::set(&mut extension, n, v.clone())));
    if let Some(modifiers) = value.get("modifierExtension").filter(|m| *kind != "Contributor" && !tree::is_empty(m)) {
        tree::add_extension(&mut extension, tree::with(&[("url", tree::string("modifierExtension")), ("extension", modifiers.clone())]));
    }
    for (element, of) in elements.split_whitespace().filter_map(|e| e.split_once(':')) {
        if !of.is_empty() {
            add_parts(&value, &mut extension, &[(element, &format!("value{of}"))]);
        } else if let Some(v) = tree::choice(&value, element) {
            let mut part = tree::with(&[("url", tree::string(element))]);
            let named = format!("value{}", crate::fhirpath::text::capitalize(v.type_name));
            super::set_primitive(&mut part, &named, Primitive { value: v.value.cloned(), extra: v.extra.cloned() });
            tree::add_extension(&mut extension, part);
        }
    }
    if let Some(range) = value.get("referenceRange").filter(|r| *kind == "SubstanceAmount" && !tree::is_empty(r)) {
        let mut part = tree::with(&[("url", tree::string("referenceRange"))]);
        ["id", "extension"].iter().for_each(|n| range.get(n).into_iter().for_each(|v| tree::set(&mut part, n, v.clone())));
        add_parts(range, &mut part, &[("lowLimit", "valueQuantity"), ("highLimit", "valueQuantity")]);
        tree::add_extension(&mut extension, part);
    }
    tree::add_extension(&mut extension, tree::make_extension(DATATYPE, ("valueCode", tree::string(kind))));
    tree::add_extension(node, extension);
}

/// The role is a code now. Of another concept the first coding is in an extension.
fn variable_role(definition: &mut Node) {
    const SYSTEM: &str = "http://terminology.hl7.org/CodeSystem/variable-role";
    const URL: &str = "http://hl7.org/fhir/6.0/StructureDefinition/extension-Evidence.variableDefinition.variableRole";
    let Some(role) = tree::remove(definition, "variableRole") else { return };
    let mut made = tree::object();
    ["id", "extension"].iter().for_each(|n| role.get(n).into_iter().for_each(|v| tree::set(&mut made, n, v.clone())));
    let is_coded = |code: &&str| role.list("coding").iter().any(|c| c.str_at("system") == Some(SYSTEM) && c.str_at("code") == Some(code));
    if let Some(code) = ["population", "exposure", "outcome", "covariate"].iter().find(|c| is_coded(c)) {
        tree::set_text(definition, "variableRole", code);
    } else {
        let mut extension = tree::with(&[("url", tree::string(URL))]);
        role.list("coding").first().into_iter().for_each(|c| tree::set(&mut extension, "valueCoding", c.clone()));
        tree::add_extension(&mut made, extension);
    }
    if !tree::is_empty(&made) {
        tree::set(definition, "_variableRole", made);
    }
}

fn scope(node: &mut Node) {
    let Some(scope) = tree::remove(node, "scope") else { return };
    let mut extension = tree::with(&[("url", tree::string("http://hl7.org/fhir/StructureDefinition/valueset-scope"))]);
    for name in ["inclusionCriteria", "exclusionCriteria"] {
        if tree::has(&scope, name) {
            let mut part = tree::with(&[("url", tree::string(name))]);
            scope.str_at(name).into_iter().for_each(|text| tree::set_text(&mut part, "valueString", text));
            tree::add_extension(&mut extension, part);
        }
    }
    if !extension.list("extension").is_empty() {
        tree::add_extension(node, extension);
    }
}

/// Java adds the modifying extensions twice, and what asks for any answer wins over what asks for one.
fn stu3_item(item: &mut Node) {
    if !item.list("modifierExtension").is_empty() {
        let all = tree::list_mut(item, "modifierExtension");
        all.extend_from_within(..);
    }
    each(item, "enableWhen", |e| {
        if tree::has(e, "hasAnswer") {
            tree::remove_choice(e, "answer");
        }
    });
    each(item, "item", stu3_item);
}

/// The parameters that say what the profile said.
fn expansion_profile(node: &mut Node) -> Result<(), String> {
    const TEXTS: [(&str, &str); 4] = [("url", "profile-url"), ("version", "profile-version"), ("name", "profile-name"), ("status", "profile-status")];
    const FLAGS: [&str; 5] = ["includeDefinition", "activeOnly", "excludeNested", "excludeNotForUI", "excludePostCoordinated"];
    let mut flags = FLAGS.iter().chain(&["includeDesignations", "limitedExpansion"]);
    if flags.any(|n| tree::has(node, n) && node.get(n).is_none()) {
        return Err(no_flag("dstu3"));
    }
    if tree::has(node, "status") && node.get("status").is_none() {
        let status = "org.hl7.fhir.dstu3.model.ExpansionProfile.getStatus()";
        return Err(format!("Cannot invoke \"org.hl7.fhir.dstu3.model.Enumerations$PublicationStatus.toCode()\" because the return value of \"{status}\" is null"));
    }
    let mut parameters = Vec::new();
    let mut add = |name: &str, kind: &str, value: Node| parameters.push(tree::with(&[("name", tree::string(name)), (kind, value)]));
    let system = |n: &Node, version: &str| tree::string(&format!("{}|{}", n.str_at("system").unwrap_or("null"), n.str_at(version).unwrap_or("null")));
    for (name, parameter) in TEXTS {
        node.str_at(name).into_iter().for_each(|text| add(parameter, "valueString", tree::string(text)));
    }
    for fixed in node.list("fixedVersion") {
        let modes = [("default", "system-version"), ("check", "check-system-version"), ("override", "force-system-version")];
        let known = modes.iter().find(|(mode, _)| fixed.str_at("mode") == Some(mode));
        known.into_iter().for_each(|(_, parameter)| add(parameter, "valueString", system(fixed, "version")));
    }
    node.get("excludedSystem").into_iter().for_each(|s| add("exclude-system", "valueString", system(s, "version")));
    let mut flag = |name: &str| node.get(name).into_iter().for_each(|v| add(name, "valueBoolean", v.clone()));
    flag("includeDesignations");
    for designation in node.get("designation").and_then(|d| d.get("include")).map_or(&[][..], |i| i.list("designation")) {
        let language = tree::has(designation, "language").then(|| tree::string(&format!("urn:ietf:bcp:47|{}", designation.str_at("language").unwrap_or("null"))));
        let of_use = designation.get("use").map(|u| system(u, "code"));
        language.into_iter().chain(of_use).for_each(|text| add("designation", "valueString", text));
    }
    let mut flag = |name: &str| node.get(name).into_iter().for_each(|v| add(name, "valueBoolean", v.clone()));
    FLAGS.iter().for_each(|name| flag(name));
    // Java gives it the name of the one before.
    node.get("displayLanguage").into_iter().for_each(|v| add("excludePostCoordinated", "valueString", v.clone()));
    node.get("limitedExpansion").into_iter().for_each(|v| add("limitedExpansion", "valueBoolean", v.clone()));
    *node = tree::with(&[("resourceType", tree::string("Parameters"))]);
    if !parameters.is_empty() {
        tree::set(node, "parameter", tree::array(parameters));
    }
    Ok(())
}

/// Each code and each detail becomes an evidence with the extensions of the whole. From R4, one code and one detail are one
/// evidence, and others are marked with the index of the one that they were in.
fn evidence(node: &mut Node, release: Release) -> Result<(), String> {
    const INDEX: &str = "http://hl7.org/fhir/tools/StructureDefinition/conversion-group-index";
    let mut made = Vec::new();
    for (i, entry) in node.list("evidence").iter().enumerate() {
        let mut own = tree::object();
        ["id", "extension"].iter().for_each(|n| entry.get(n).into_iter().for_each(|v| tree::set(&mut own, n, v.clone())));
        let parts: Vec<(&str, &Node)> = [("concept", "code"), ("reference", "detail")].iter().flat_map(|(n, name)| entry.list(name).iter().map(move |v| (*n, v))).collect();
        let is_pair = release == Release::R4 && entry.list("code").len() == 1 && entry.list("detail").len() == 1;
        for group in parts.chunks(if is_pair { 2 } else { 1 }) {
            let mut reference = own.clone();
            for (name, value) in group {
                let mut value = (*value).clone();
                if *name == "reference" {
                    table::convert_type(&mut value, "Reference", release)?;
                }
                tree::set(&mut reference, name, value);
            }
            if release == Release::R4 && parts.len() > 1 && !is_pair {
                tree::add_extension(&mut reference, tree::make_extension(INDEX, ("valueInteger", tree::number(i))));
            }
            made.push(reference);
        }
    }
    tree::remove(node, "evidence");
    if !made.is_empty() {
        tree::set(node, "evidence", tree::array(made));
    }
    Ok(())
}

/// The date has no time any more. In R4 the whole is kept in an extension.
fn day_of_consent(node: &mut Node, release: Release) -> Result<(), String> {
    if release == Release::R4 {
        drop(take_extensions(node, CONSENT_TIME));
    }
    let Some(moment) = tree::primitives(node, "dateTime").into_iter().next() else { return Ok(()) };
    let Some(text) = moment.text() else { return Ok(()) };
    let day = text.get(..10).ok_or_else(|| format!("begin 0, end 10, length {}", text.len()))?;
    let day = Primitive { value: Some(tree::string(day)), extra: moment.extra.clone() };
    if text.len() > 10 && release == Release::R4 {
        let mut extension = tree::with(&[("url", tree::string(CONSENT_TIME))]);
        super::set_primitive(&mut extension, "valueDateTime", moment);
        tree::add_extension(node, extension);
    }
    super::set_primitive(node, "dateTime", day);
    Ok(())
}

/// What a provision of R4 is for: types of resources and other classes have an element each.
fn classes(provision: &mut Node, release: Release) {
    const TYPES: [&str; 2] = ["http://hl7.org/fhir/resource-types", "http://hl7.org/fhir/fhir-types"];
    if release != Release::R4 || provision.list("class").is_empty() {
        return;
    }
    for class in tree::remove(provision, "class").as_ref().and_then(Node::as_array).unwrap_or(&[]) {
        let is_type = class.str_at("system").is_some_and(|s| TYPES.contains(&s));
        tree::list_mut(provision, if is_type { "resourceType" } else { "documentType" }).push(class.clone());
    }
}

/// The address and the telecoms of an organization are contacts now. With one address in R4 they are one.
fn own_contacts(node: &mut Node, release: Release) {
    let mut take = |name: &str| tree::remove(node, name).and_then(|v| v.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
    let (telecoms, addresses) = (take("telecom"), take("address"));
    let mut contacts: Vec<Node> = addresses.into_iter().map(|a| tree::with(&[("address", a)])).collect();
    if !telecoms.is_empty() {
        if contacts.is_empty() || contacts.len() > 1 && release == Release::R4 {
            contacts.insert(0, tree::object());
        }
        tree::set(&mut contacts[0], "telecom", tree::array(telecoms));
    }
    if !contacts.is_empty() {
        let others = take("contact");
        tree::set(node, "contact", tree::array(contacts.into_iter().chain(others).collect()));
    }
}

/// An animal is in an extension now.
fn animal(node: &mut Node) {
    let Some(animal) = tree::remove(node, "animal") else { return };
    let mut extension = tree::with(&[("url", tree::string("http://hl7.org/fhir/StructureDefinition/patient-animal"))]);
    ["id", "extension"].iter().for_each(|n| animal.get(n).into_iter().for_each(|v| tree::set(&mut extension, n, v.clone())));
    add_parts(&animal, &mut extension, &["species", "breed", "genderStatus"].map(|n| (n, "valueCodeableConcept")));
    tree::add_extension(node, extension);
}

/// Patients and other persons who pay have an element of their own.
fn payers(node: &mut Node) {
    let is_person = |r: &Node| {
        let kind = r.str_at("type").or_else(|| Some(r.str_at("reference")?.split_once('/')?.0));
        matches!(kind.and_then(|t| t.rsplit('/').next()), Some("Patient" | "RelatedPerson"))
    };
    let (persons, others): (Vec<Node>, Vec<Node>) = node.list("payor").iter().cloned().partition(is_person);
    if persons.is_empty() {
        return;
    }
    tree::remove(node, "payor");
    if !others.is_empty() {
        tree::set(node, "payor", tree::array(others));
    }
    tree::set(node, "paymentBy", tree::array(persons.into_iter().map(|p| tree::with(&[("party", p)])).collect()));
}

/// The place and the form are one structure now.
fn included_structure(node: &mut Node) {
    let mut structure = tree::object();
    for (old, new) in [("location", "structure"), ("locationQualifier", "qualifier"), ("morphology", "morphology")] {
        if let Some(value) = tree::remove(node, old) {
            let value = if old == "morphology" { tree::array(vec![value]) } else { value };
            tree::set(&mut structure, new, value);
        }
    }
    if !tree::is_empty(&structure) {
        tree::set(node, "includedStructure", tree::array(vec![structure]));
    }
}

/// The sizes belong to the content if that is there. What becomes an extension has an order of its own.
fn media(node: &mut Node) {
    const ORDER: [&str; 12] = ["partOf", "view", "reasonCode", "deviceName", "device", "note", "status", "createdDateTime", "height", "width", "frames", "duration"];
    if let Some(mut content) = tree::remove(node, "content") {
        for name in &ORDER[8..] {
            let extension = format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-Attachment.{name}");
            if !tree::has_extension(&content, &extension) {
                let size = tree::primitives(node, name).into_iter().next();
                tree::remove_element(node, name);
                size.into_iter().for_each(|s| super::set_primitive(&mut content, name, s));
            }
        }
        tree::set(node, "content", content);
    }
    for name in ORDER {
        for name in [name, &format!("_{name}")] {
            let moved = tree::remove(node, name);
            moved.into_iter().for_each(|v| tree::set(node, name, v));
        }
    }
}

/// A list of one that is no list.
fn single(node: &mut Node, name: &str) {
    let value = tree::primitives(node, name).into_iter().next();
    tree::remove_element(node, name);
    value.into_iter().for_each(|v| super::set_primitive(node, name, v));
}

/// Only the first provision has a type that became the decision of the consent. In R4 each that is not the opposite of the
/// one around it keeps its type in an extension.
fn nested_provision(provision: &mut Node, expected: Option<&'static str>, release: Release) {
    classes(provision, release);
    let kind = tree::primitives(provision, "type").into_iter().next();
    tree::remove_element(provision, "type");
    let inner = opposite(kind.as_ref().and_then(Primitive::text).or(expected));
    if let Some(kind) = kind.filter(|k| release == Release::R4 && (k.text() != expected || k.extra.is_some())) {
        let mut extension = tree::with(&[("url", tree::string("http://hl7.org/fhir/4.0/StructureDefinition/extension-Consent.provision.type"))]);
        super::set_primitive(&mut extension, "valueCode", kind);
        tree::list_mut(provision, "modifierExtension").push(extension);
    }
    each(provision, "provision", |p| nested_provision(p, inner, release));
}

fn opposite(kind: Option<&str>) -> Option<&'static str> {
    match kind {
        Some("deny") => Some("permit"),
        Some("permit") => Some("deny"),
        _ => None,
    }
}

fn closure(node: &mut Node) {
    let Some(closure) = tree::remove(node, "closure") else { return };
    let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-TerminologyCapabilities.closure";
    let mut extension = tree::with(&[("url", tree::string(url))]);
    ["id", "extension"].iter().for_each(|n| closure.get(n).into_iter().for_each(|v| tree::set(&mut extension, n, v.clone())));
    add_parts(&closure, &mut extension, &[("translation", "valueBoolean")]);
    tree::add_extension(node, extension);
}

/// Puts the rate to the dose. Up to R3 a dosage had one of each, which belong together.
pub fn join_rate(dosage: &mut Node) {
    if dosage.list("doseAndRate").len() == 2 {
        let entries = tree::list_mut(dosage, "doseAndRate");
        let rate = entries.pop().expect("the second");
        rate.as_object().into_iter().flat_map(|o| &o.props).for_each(|p| tree::set(&mut entries[0], &p.name, p.value.clone()));
    }
}

/// `none` is no code any more, and only from R4 is there a trace of it.
fn no_type_mode(group: &mut Node, release: Release) {
    if group.str_at("typeMode") != Some("none") {
        return;
    }
    tree::remove(group, "typeMode");
    if let Some(mut extra) = tree::remove(group, "_typeMode").filter(|_| release == Release::R4) {
        let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-StructureMap.group.typeMode";
        tree::add_extension(&mut extra, tree::make_extension(url, ("valueCode", tree::string("none"))));
        tree::set(group, "_typeMode", extra);
    }
}

/// The table makes a step of each dosage. In R4 those with the same sequence are one step, and else all are.
fn dosages(node: &mut Node, name: &str, release: Release) -> Result<(), String> {
    const SEQUENCE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-Dosage.sequence";
    let Some(instruction) = tree::get_mut(node, name) else { return Ok(()) };
    let mut dosages: Vec<Node> = instruction.list("step").iter().flat_map(|s| s.list("component").iter().cloned()).collect();
    if release != Release::R4 {
        if release == Release::R3 {
            dosages.iter_mut().for_each(join_rate);
        }
        // Each dosage writes it anew.
        if let Some(last) = dosages.last().filter(|_| tree::has(instruction, "renderedInstruction")) {
            tree::remove_element(instruction, "renderedInstruction");
            super::set_primitive(instruction, "renderedInstruction", tree::primitives(last, "patientInstruction").into_iter().next().unwrap_or_default());
        }
        tree::set(instruction, "step", tree::array(vec![tree::with(&[("component", tree::array(dosages))])]));
        return Ok(());
    }
    if dosages.iter().all(tree::is_empty) {
        tree::remove_element(node, name);
        return Ok(());
    }
    let sequence = |d: &Node| tree::extension(d, SEQUENCE).and_then(|e| e.get("valueInteger")?.primitive_text()?.parse_number::<i64>().ok());
    if dosages.iter().any(|d| sequence(d).is_none() && tree::has_extension(d, SEQUENCE)) {
        let value = "org.hl7.fhir.r4.model.IntegerType.getValue()";
        return Err(format!("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"{value}\" is null"));
    }
    let mut sorted: Vec<(usize, Option<i64>)> = dosages.iter().map(sequence).enumerate().collect();
    sorted.sort_by_key(|(_, s)| s.unwrap_or(i64::from(i32::MAX)));
    // One without a sequence can be sorted between two with the last number, which are one step all the same.
    let mut groups: Vec<(Option<i64>, Vec<usize>)> = Vec::new();
    for (index, sequence) in sorted {
        match groups.iter_mut().find(|(s, _)| s.is_some() && *s == sequence) {
            Some((_, group)) => group.push(index),
            None => groups.push((sequence, vec![index])),
        }
    }
    let is_reordered = !groups.iter().flat_map(|(_, group)| group).is_sorted();
    let is_single = dosages.len() == 1;
    let mut steps: Vec<Vec<Node>> = Vec::new();
    for (i, (sequence, group)) in groups.iter().enumerate() {
        steps.push(Vec::new());
        for index in group {
            // One with nothing in it is no object yet.
            let mut component = Some(&dosages[*index]).filter(|d| d.as_object().is_some()).cloned().unwrap_or_else(tree::object);
            if is_reordered {
                let index = ("valueInteger", tree::number(index));
                tree::add_extension(&mut component, tree::make_extension("http://hl7.org/fhir/tools/StructureDefinition/conversion-group-index", index));
            }
            let is_plain = tree::extension(&component, SEQUENCE).is_some_and(|e| e.get("_valueInteger").is_none());
            if !is_single && *sequence == Some(i as i64 + 1) && is_plain {
                tree::remove_extensions(&mut component, |u| u == SEQUENCE);
            }
            if !is_single && sequence.is_none() {
                let absent = tree::make_extension("http://hl7.org/fhir/StructureDefinition/data-absent-reason", ("valueCode", tree::string("not-applicable")));
                let none = tree::with(&[("extension", tree::array(vec![absent]))]);
                tree::add_extension(&mut component, tree::make_extension(SEQUENCE, ("_valueInteger", none)));
            }
            steps[i].push(component);
        }
    }
    let steps = steps.into_iter().map(|components| step(components, release)).collect::<Result<_, _>>()?;
    tree::set(instruction, "step", tree::array(steps));
    Ok(())
}

/// The first dosage of a step has what belongs to the step.
fn step(mut components: Vec<Node>, release: Release) -> Result<Node, String> {
    const PATH: &str = "ActivityDefinition.dosageInstruction.step";
    // No text: a release and the names of properties.
    const NAMES: &str = "6.0 start end count safety";
    let is_of_step = |u: &str| u.strip_prefix("http://hl7.org/fhir/6.0/StructureDefinition/extension-").is_some_and(|u| {
        u.strip_prefix(PATH).and_then(|n| n.strip_prefix('.')).is_some_and(|n| NAMES[4..].split(' ').any(|known| known == n))
    });
    let mut step = tree::object();
    let first = &mut components[0];
    first.list("extension").to_vec().into_iter().filter(|e| e.str_at("url").is_some_and(is_of_step)).for_each(|e| tree::add_extension(&mut step, e));
    tree::remove_extensions(first, is_of_step);
    let names = super::restored::Restored::read(NAMES).collect::<Vec<_>>();
    super::restored::restore(&mut step, PATH, "", "DosageDetailsStepComponent", &names, release == Release::R4)?;
    tree::set(&mut step, "component", tree::array(components));
    Ok(step)
}

/// The packages of an R3 guide have no ids, but the resources name the groupings that are made of them.
fn stu3_guide(node: &mut Node) {
    let mut count = 0;
    each(node, "package", |p| {
        count += 1;
        if p.as_object().is_none() {
            *p = tree::object();
        }
        let id = p.str_at("id").map_or_else(|| format!("p{count}"), str::to_string);
        tree::set_text(p, "id", &id);
        each(p, "resource", |r| {
            if r.as_object().is_none() {
                *r = tree::object();
            }
            tree::set_text(r, "groupingId", &id);
            // What it is an example for says that it is one.
            if r.get("exampleFor").is_some() {
                tree::remove_element(r, "example");
            }
        });
    });
    each(node, "dependency", |d| {
        for name in ["packageId", "version"] {
            let url = format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-ImplementationGuide.dependsOn.{name}");
            if let Some(text) = tree::extension_text(d, &url).map(str::to_string) {
                tree::set_text(d, name, &text);
            }
        }
    });
}

/// Java takes the text of the value, and not what belongs to it.
fn plain_identifier(node: &mut Node) {
    tree::get_mut(node, "identifier").into_iter().for_each(|i| drop(tree::remove(i, "_value")));
}

fn improvement_notation(node: &mut Node) -> Result<(), String> {
    let source = "org.hl7.fhir.dstu3.model.Measure.getImprovementNotation()";
    let missing = || Err(format!("Cannot invoke \"String.toLowerCase()\" because the return value of \"{source}\" is null"));
    let Some(text) = node.str_at("improvementNotation").map(str::to_string) else {
        return if tree::has(node, "improvementNotation") { missing() } else { Ok(()) };
    };
    let words = text.to_lowercase();
    let code = match () {
        _ if words.contains("increase") || words.contains("higher") => Some("increase"),
        _ if words.contains("decrease") || words.contains("lower") => Some("decrease"),
        _ => None,
    };
    let mut concept = tree::object();
    if let Some(code) = code {
        let system = tree::string("http://terminology.hl7.org/CodeSystem/measure-improvement-notation");
        let coding = tree::with(&[("system", system), ("code", tree::string(code))]);
        tree::set(&mut concept, "coding", tree::array(vec![coding]));
    }
    tree::set_text(&mut concept, "text", &text);
    tree::remove_element(node, "improvementNotation");
    tree::set(node, "improvementNotation", concept);
    Ok(())
}

/// A property has one value now, so one with several becomes several. The first keeps the id and the extensions.
fn single_values(node: &mut Node) {
    if node.list("property").is_empty() {
        return;
    }
    let mut properties = Vec::new();
    for property in node.list("property") {
        let mut base = property.clone();
        let values: Vec<(&str, Node)> =
            ["valueQuantity", "valueCode"].iter().flat_map(|n| property.list(n).iter().map(|v| (*n, v.clone()))).collect();
        if values.len() < 2 {
            properties.push(base);
            continue;
        }
        for (name, value) in values {
            ["valueQuantity", "valueCode"].iter().for_each(|n| drop(tree::remove(&mut base, n)));
            tree::set(&mut base, name, tree::array(vec![value]));
            properties.push(base.clone());
            ["id", "extension", "modifierExtension"].iter().for_each(|n| drop(tree::remove(&mut base, n)));
        }
    }
    tree::set(node, "property", tree::array(properties));
}

/// Destinations are numbered after the origins.
fn test_systems(node: &mut Node) {
    let index = |n: &Node| n.get("index").and_then(Node::primitive_text).and_then(|t| t.parse_number::<i64>().ok());
    let offset = node.list("origin").iter().filter_map(index).max().unwrap_or(0).max(0);
    if offset > 0 {
        renumber(node, offset);
    }
}

fn renumber(node: &mut Node, offset: i64) {
    let add = |node: &mut Node, name: &str| {
        if let Some(n) = node.get(name).and_then(Node::primitive_text).and_then(|t| t.parse_number::<i64>().ok()) {
            tree::set(node, name, tree::number((n as i32).wrapping_add(offset as i32)));
        }
    };
    each(node, "destination", |d| add(d, "index"));
    if let Some(metadata) = tree::get_mut(node, "metadata") {
        each(metadata, "capability", |c| add(c, "destination"));
    }
    let action = |a: &mut Node| tree::get_mut(a, "operation").into_iter().for_each(|o| add(o, "destination"));
    each(node, "test", |t| each(t, "action", action));
    for name in ["setup", "teardown"] {
        tree::get_mut(node, name).into_iter().for_each(|n| each(n, "action", action));
    }
}

/// The title is the display of the profile, or else its code.
fn titled_system(system: &mut Node) {
    let profile = system.list("extension").iter().find(|e| e.str_at("url").is_some_and(|u| u.ends_with("ation.profile") || u.ends_with("origin.profile")));
    if let Some(display) = profile.and_then(|p| p.get("valueCoding")?.str_at("display")).map(str::to_string) {
        tree::set_text(system, "title", &display);
    }
}

/// The tree of links becomes a list of nodes and one of the links between them.
#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    links: Vec<Node>,
}

fn graph(node: &mut Node) {
    let mut start = std::mem::replace(node, tree::object());
    if let Some(id) = start.str_at("start").filter(|s| s.java_trim() != *s).map(|s| s.java_trim().to_string()) {
        tree::set_text(&mut start, "start", &id);
    }
    for p in start.as_object().into_iter().flat_map(|o| &o.props) {
        if !matches!(tree::plain(&p.name), "start" | "profile" | "link") {
            tree::set(node, &p.name, p.value.clone());
        }
    }
    if !["start", "_start", "profile", "_profile"].iter().any(|n| start.get(n).is_some()) {
        return;
    }
    let mut graph = Graph::default();
    let id = graph.add_node(&start, "start");
    start.list("link").iter().for_each(|l| graph.add_link(&id, l));
    tree::set_text(node, "start", &id);
    tree::set(node, "node", tree::array(graph.nodes));
    if !graph.links.is_empty() {
        tree::set(node, "link", tree::array(graph.links));
    }
}

fn copy(from: &Node, to: &mut Node, names: &[&str]) {
    for name in names {
        if let Some(value) = tree::primitives(from, name).into_iter().next() {
            super::set_primitive(to, name, value);
        }
    }
}

impl Graph {
    /// Adds a node for the start or for the target of a link, and gives its id.
    fn add_node(&mut self, source: &Node, type_name: &str) -> String {
        let mut node = tree::object();
        let of = |name: &str| {
            let url = format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-GraphDefinition.node.{name}");
            let extension = source.list("extension").iter().find(|e| e.str_at("url") == Some(&url))?;
            let value = tree::choice(extension, "value")?;
            Some(Primitive { value: value.value.cloned(), extra: value.extra.cloned() })
        };
        let generated = Primitive { value: Some(tree::string(&format!("node{}", self.nodes.len()))), extra: None };
        super::set_primitive(&mut node, "nodeId", of("nodeId").unwrap_or(generated));
        of("description").into_iter().for_each(|d| super::set_primitive(&mut node, "description", d));
        if type_name == "type" {
            copy_own(source, &mut node);
            tree::remove_extensions(&mut node, |u| u.contains("/extension-GraphDefinition.node."));
        }
        if let Some(kind) = tree::primitives(source, type_name).into_iter().next() {
            super::set_primitive(&mut node, "type", kind);
        }
        copy(source, &mut node, &["profile"]);
        let id = node.str_at("nodeId").unwrap_or_default().to_string();
        self.nodes.push(node);
        id
    }

    fn add_link(&mut self, source: &str, link: &Node) {
        const SAME: [&str; 5] = ["description", "min", "max", "path", "sliceName"];
        let targets = link.list("target");
        for i in 0..targets.len().max(1) {
            let mut made = tree::object();
            if i == 0 {
                copy_own(link, &mut made);
            }
            copy(link, &mut made, &SAME);
            tree::set_text(&mut made, "sourceId", source);
            let Some(target) = targets.get(i) else {
                self.links.push(made);
                return;
            };
            let id = self.add_node(target, "type");
            tree::set_text(&mut made, "targetId", &id);
            copy(target, &mut made, &["params"]);
            if !target.list("compartment").is_empty() {
                tree::set(&mut made, "compartment", tree::array(target.list("compartment").iter().map(compartment).collect()));
            }
            self.links.push(made);
            target.list("link").iter().for_each(|l| self.add_link(&id, l));
        }
    }
}

fn copy_own(from: &Node, to: &mut Node) {
    for name in ["id", "extension", "modifierExtension"] {
        from.get(name).into_iter().for_each(|v| tree::set(to, name, v.clone()));
    }
}

fn compartment(old: &Node) -> Node {
    let mut new = old.clone();
    match old.str_at("use") {
        Some("condition") => tree::set_text(&mut new, "use", "where"),
        Some("requirement") => tree::set_text(&mut new, "use", "requires"),
        _ => {}
    }
    new
}

/// Contexts are variables now. Another type, or none, is kept in an extension.
fn contexts(rule: &mut Node) {
    const TYPE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-StructureMap.group.rule.target.contextType";
    each(rule, "target", |t| {
        let kind = tree::primitives(t, "contextType").into_iter().next();
        let (has_context, is_variable) = (t.get("context").is_some(), kind.as_ref().is_some_and(|k| k.text() == Some("variable") && k.extra.is_none()));
        tree::remove_element(t, "contextType");
        if (kind.is_some() || has_context) && !(is_variable && has_context) {
            let mut extension = tree::with(&[("url", tree::string(TYPE))]);
            super::set_primitive(&mut extension, "valueCode", kind.unwrap_or_default());
            tree::add_extension(t, extension);
        }
    });
    each(rule, "rule", contexts);
}

/// A system and its version are one address now.
fn state_version(group: &mut Node, name: &str, version_name: &str, release: Release) {
    let version = tree::primitives(group, version_name).into_iter().next().unwrap_or_default();
    tree::remove_element(group, version_name);
    let system = group.str_at(name).map(str::to_string);
    if let (Some(system), Some(version)) = (&system, version.text()) {
        tree::set_text(group, name, &format!("{system}|{version}"));
    }
    if release == Release::R4 && (version.extra.is_some() || system.is_none() && version.value.is_some()) {
        let url = format!("http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.{version_name}");
        let mut extension = tree::with(&[("url", tree::string(&url))]);
        super::set_primitive(&mut extension, "valueString", version);
        tree::add_extension(tree::child_mut(group, &format!("_{name}")), extension);
    }
}

fn output_languages(node: &mut Node) {
    let codes: Vec<Primitive> = node.list("languageCode").iter().map(|concept| {
        let mut codings = concept.list("coding").iter().rev();
        let coding = codings.find(|c| c.str_at("system") == Some("urn:ietf:bcp:47"));
        let extra = ["id", "extension"].iter().filter_map(|n| Some((*n, concept.get(n)?.clone()))).collect::<Vec<_>>();
        Primitive { value: coding.and_then(|c| c.get("code")).cloned(), extra: Some(tree::with(&extra)).filter(|e| !tree::is_empty(e)) }
    }).collect();
    if !codes.is_empty() {
        tree::set_primitives(node, "outputLanguage", codes);
    }
}

fn concept_map(node: &mut Node, release: Release) -> Result<(), String> {
    let mut attributes: Vec<(String, String)> = Vec::new();
    let known = node.list("additionalAttribute").iter().map(|a| (a.str_at("code").unwrap_or_default().to_string(), a.str_at("uri").unwrap_or_default().to_string()));
    attributes.extend(known);
    let first = attributes.len();
    let mut result = Ok(());
    each(node, "group", |g| each(g, "element", |e| {
        let targets = tree::remove(e, "target").and_then(|t| t.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
        let mut kept = Vec::new();
        for mut target in targets {
            if target.str_at("equivalence") == Some("unmatched") {
                if result.is_ok() {
                    result = unmatched(e, target, release);
                }
                continue;
            }
            for list in ["dependsOn", "product"] {
                each(&mut target, list, |o| {
                    if result.is_ok() {
                        result = other_element(o, list, release, &mut attributes);
                    }
                });
            }
            kept.push(target);
        }
        if !kept.is_empty() {
            tree::set(e, "target", tree::array(kept));
        }
    }));
    let new = attributes[first..].iter().map(|(code, uri)| tree::with(&[("code", tree::string(code)), ("uri", tree::string(uri))]));
    let new: Vec<Node> = new.collect();
    if !new.is_empty() {
        tree::list_mut(node, "additionalAttribute").extend(new);
    }
    result
}

/// A code without a target. What was said about that is in extensions of the code.
fn unmatched(element: &mut Node, target: Node, release: Release) -> Result<(), String> {
    const PATH: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ConceptMap.group.element.target";
    tree::set(element, "noMap", tree::boolean(true));
    if release <= Release::R3 {
        return Ok(());
    }
    if let Some(extra) = target.get("_equivalence").filter(|_| release == Release::R4) {
        tree::set(element, "_noMap", extra.clone());
    }
    if let Some(comment) = tree::primitives(&target, "comment").into_iter().next() {
        let url = format!("{PATH}.comment");
        if element.list("extension").iter().any(|e| e.str_at("url") == Some(&url)) {
            return Err("A source can only have one 'unmatched' relationship. Consider using 'disjoint' ".into());
        }
        let mut extension = tree::with(&[("url", tree::string(&url))]);
        super::set_primitive(&mut extension, "valueString", comment);
        tree::add_extension(element, extension);
    }
    for name in ["dependsOn", "product"].into_iter().filter(|_| release == Release::R4) {
        for other in target.list(name) {
            let mut extension = tree::with(&[("url", tree::string(&format!("{PATH}.{name}")))]);
            copy_own(other, &mut extension);
            for (part, kind) in [("property", "valueUri"), ("system", "valueCanonical"), ("value", "valueString"), ("display", "valueString")] {
                if let Some(value) = tree::primitives(other, part).into_iter().next() {
                    let mut e = tree::with(&[("url", tree::string(part))]);
                    super::set_primitive(&mut e, kind, value);
                    tree::add_extension(&mut extension, e);
                }
            }
            tree::add_extension(element, extension);
        }
    }
    Ok(())
}

/// What a mapping depends on, or its product: an attribute, named by a code, with a text or a coding. Only from R4 the
/// extensions of the texts are kept.
fn other_element(node: &mut Node, path: &str, release: Release, attributes: &mut Vec<(String, String)>) -> Result<(), String> {
    let keep = |mut p: Primitive| {
        p.extra = p.extra.filter(|_| release == Release::R4);
        p
    };
    let mut take = |name: &str| {
        let found = tree::primitives(node, name).into_iter().next();
        tree::remove_element(node, name);
        found
    };
    let (property, system, display) = (take("property"), take("system"), take("display"));
    let value = take(if release <= Release::R3 { "code" } else { "value" });
    if let Some(property) = property.map(keep) {
        if release == Release::R4 && property.value.is_none() && !attributes.is_empty() {
            return Err("Cannot invoke \"String.equals(Object)\" because \"property\" is null".into());
        }
        let attribute = Primitive { value: property.text().map(|uri| tree::string(&resources::attribute_code(uri, attributes))), extra: property.extra };
        super::set_primitive(node, "attribute", attribute);
    }
    if let Some(system) = system {
        let mut coding = tree::object();
        for (name, part) in [("system", Some(system)), ("code", value), ("display", display)] {
            part.map(keep).into_iter().for_each(|p| super::set_primitive(&mut coding, name, p));
        }
        if !tree::is_empty(&coding) {
            tree::set(node, "valueCoding", coding);
        }
    } else if let Some(value) = value {
        super::set_primitive(node, "valueString", value);
    }
    if release == Release::R4 {
        let path = format!("ConceptMap.group.element.target.{path}");
        // No text: a release and the names of properties.
        let names = super::restored::Restored::read("5.0 value valueSet").collect::<Vec<_>>();
        let _ = super::restored::restore(node, &path, "", "OtherElementComponent", &names, true);
    }
    Ok(())
}

fn guide(node: &mut Node) {
    let Some(definition) = tree::get_mut(node, "definition") else { return };
    if let Some(page) = tree::get_mut(definition, "page") {
        guide_page(page);
    }
    each(definition, "parameter", guide_parameter);
    // Parameters that FHIR does not know are in extensions.
    for e in take_extensions(definition, "http://hl7.org/fhir/tools/StructureDefinition/ig-parameter") {
        let mut parameter = tree::object();
        let part = |name: &str| e.list("extension").iter().find(|e| e.str_at("url") == Some(name)).and_then(|e| tree::choice(e, "value"));
        let system = ("system", tree::string("http://hl7.org/fhir/tools/CodeSystem/ig-parameters"));
        let mut code = tree::with(&[system]);
        if let Some(c) = part("code") {
            super::set_primitive(&mut code, "code", Primitive { value: c.value.cloned(), extra: c.extra.cloned() });
        }
        tree::set(&mut parameter, "code", code);
        if let Some(v) = part("value") {
            super::set_primitive(&mut parameter, "value", Primitive { value: v.value.cloned(), extra: v.extra.cloned() });
        }
        tree::list_mut(definition, "parameter").push(parameter);
    }
}

/// A page may have its name and another source in extensions.
fn guide_page(page: &mut Node) {
    const SOURCE: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ImplementationGuide.definition.page.source";
    if let Some(name) = take_extensions(page, "http://hl7.org/fhir/tools/StructureDefinition/ig-page-name").first() {
        if let Some(value) = tree::primitives(name, "valueUrl").into_iter().next() {
            super::set_primitive(page, "name", value);
        }
    }
    for source in take_extensions(page, SOURCE) {
        for name in ["valueMarkdown", "valueString"] {
            if let Some(value) = tree::primitives(&source, name).into_iter().next() {
                tree::remove_choice(page, "source");
                super::set_primitive(page, &name.replace("value", "source"), value);
            }
        }
    }
    // Of a reference without an address nothing is taken, and only what is made of R4 still has it.
    if page.get("sourceUrl").is_none() && tree::extension(page, "http://hl7.org/fhir/4.0/StructureDefinition/extension-ImplementationGuide.definition.page.name").is_some() {
        ["_sourceUrl", "_name"].iter().for_each(|n| drop(tree::remove(page, n)));
    }
    each(page, "page", guide_page);
}

/// Java gives the codes of FHIR one system, and all others another.
fn guide_parameter(parameter: &mut Node) {
    const KNOWN: [&str; 10] = [
        "apply", "path-resource", "path-pages", "path-tx-cache", "expansion-parameter", "rule-broken-links", "generate-xml", "generate-json",
        "generate-turtle", "html-template",
    ];
    if let Some(code) = tree::get_mut(parameter, "code").filter(|c| tree::has(c, "system") && c.str_at("code").is_some_and(|c| !KNOWN.contains(&c))) {
        tree::set_text(code, "system", "http://hl7.org/fhir/tools/CodeSystem/ig-parameters");
    }
}

fn bound_parameter(parameter: &mut Node) {
    if let Some(binding) = tree::get_mut(parameter, "binding") {
        if let Some(url) = binding.str_at("valueSet").map(|v| super::elements::value_set_for(v).to_string()) {
            tree::set_text(binding, "valueSet", &url);
        }
    }
    each(parameter, "part", bound_parameter);
}

/// The key of the other statement was a part of the address.
fn derived_statement(statement: &mut Node) {
    let Some(from) = tree::get_mut(statement, "derivedFrom") else { return };
    if let Some((reference, key)) = from.str_at("reference").and_then(|r| r.split_once('#')).map(|(r, k)| (r.to_string(), k.to_string())) {
        tree::set_text(from, "reference", &reference);
        tree::set_text(from, "key", &key);
    }
}
