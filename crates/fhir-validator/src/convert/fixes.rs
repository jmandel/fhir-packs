//! Java's corrections for known errors in published packages (`PackageHackerRN` and
//! `StructureDefinitionHacker`).

use super::{each, Release};
use crate::json::Node;
use crate::package::PackageInfo;
use crate::tree;

const FHIR_SD: &str = "http://hl7.org/fhir/StructureDefinition/";

const BINDING_DEFINITION: &str = "http://hl7.org/fhir/tools/StructureDefinition/binding-definition";

fn elements(node: &mut Node, mut fix: impl FnMut(&mut Node)) {
    for view in ["differential", "snapshot"] {
        if let Some(view) = tree::get_mut(node, view) {
            each(view, "element", &mut fix);
        }
    }
}

fn replace_text(node: &mut Node, name: &str, from: &str, to: &str) {
    if let Some(text) = node.str_at(name).filter(|t| t.contains(from)) {
        let text = text.replace(from, to);
        tree::set_text(node, name, &text);
    }
}

fn has_path(element: &Node, path: &str) -> bool {
    element.str_at("path") == Some(path)
}

/// Replaces a binding's value set.
fn rebind(element: &mut Node, from: &str, to: &str) {
    if let Some(binding) = tree::get_mut(element, "binding") {
        if binding.str_at("valueSet") == Some(from) {
            tree::set_text(binding, "valueSet", to);
        }
    }
}

/// Corrections that Java only makes when it reads a definition from an installed package written for `release`.
pub fn fix_installed(node: &mut Node, release: Release) {
    if node.str_at("resourceType") != Some("StructureDefinition") {
        return;
    }
    let url = node.str_at("url").unwrap_or_default().to_string();
    if matches!(release, Release::R4 | Release::R4B) {
        fix_r4_structure(node, &url, release);
    }
    if release == Release::R5 && url == format!("{FHIR_SD}Base") {
        if let Some(snapshot) = tree::get_mut(node, "snapshot") {
            if let Some(root) = tree::list_mut(snapshot, "element").first_mut() {
                tree::remove(root, "constraint");
            }
        }
    }
}

/// Corrections made when a resource is read from any package.
pub fn fix_loaded(node: &mut Node) {
    if node.str_at("resourceType") != Some("StructureDefinition") {
        return;
    }
    elements(node, |e| {
        let old = "http://hl7.org/fhir/5.0.0-snapshot3/";
        replace_text(e, "definition", old, "http://hl7.org/fhir/R5/");
        if let Some(binding) = tree::get_mut(e, "binding") {
            each(binding, "extension", |x| {
                if x.str_at("url") == Some(BINDING_DEFINITION) {
                    tree::rename(x, "valueString", "valueMarkdown");
                }
            });
        }
        fix_resource_id(e);
    });
    if let Some(snapshot) = tree::get_mut(node, "snapshot") {
        each(snapshot, "element", fix_simple_quantity);
    }
}

fn fix_r4_structure(node: &mut Node, url: &str, release: Release) {
    let base = node.str_at("baseDefinition").unwrap_or_default();
    let base = base.split('|').next().unwrap_or_default();
    let vital_signs = format!("{FHIR_SD}vitalsigns");
    // JAVA-BUG(vs-1-two-steps-below): the profiles further down have the wrong expression too. Right would be to look
    // for it in each profile.
    if url == vital_signs || base == vital_signs {
        elements(node, |e| {
            each(e, "constraint", |c| {
                if c.str_at("key") == Some("vs-1") {
                    let fixed = "$this is dateTime implies $this.toString().length() >= 10";
                    tree::set_text(c, "expression", fixed);
                }
            })
        });
    }
    if url.starts_with("http://hl7.org/fhir/uv/subscriptions-backport") {
        elements(node, |e| {
            for name in ["definition", "comment", "requirements"] {
                replace_text(e, name, "http://hl7.org/fhir/R4B/", "http://hl7.org/fhir/R4/");
            }
        });
    }
    if release != Release::R4 {
        return;
    }
    match url.strip_prefix(FHIR_SD) {
        Some("example-composition") => elements(node, |e| {
            each(e, "type", |t| {
                let mut profiles = tree::primitives(t, "profile");
                for p in &mut profiles {
                    if p.text() == Some("http://hl7.org/fhir/StructureDefinition/document-section-library") {
                        p.value = Some(tree::string(
                            "http://hl7.org/fhir/StructureDefinition/example-section-library",
                        ));
                    }
                }
                tree::set_primitives(t, "profile", profiles);
            })
        }),
        Some("ClinicalImpression") => elements(node, |e| {
            if has_path(e, "ClinicalImpression.problem") {
                // The original has characters that change the direction of text.
                let comment = "e.g. The patient is a pregnant, has congestive heart failure, has an \
                               Adenocarcinoma, and is allergic to penicillin.";
                tree::set_text(e, "comment", comment);
            }
        }),
        Some("Consent") => elements(node, |e| {
            if has_path(e, "Consent.identifier") {
                if let Some(example) = tree::list_mut(e, "example").first_mut() {
                    let identifier = tree::child_mut(example, "valueIdentifier");
                    tree::set_text(identifier, "system", "http://acme.org/identifier/local/eCMS");
                }
            }
        }),
        Some("ExplanationOfBenefit") => elements(node, |e| {
            let wrong = "http://terminology.hl7.org/CodeSystem/processpriority";
            rebind(e, wrong, "http://hl7.org/fhir/ValueSet/process-priority");
        }),
        _ => {}
    }
}

/// `Resource.id` is an `id` and `Element.id` a `string`, which published definitions confuse.
fn fix_resource_id(element: &mut Node) {
    if element.get("base").and_then(|b| b.str_at("path")) != Some("Resource.id") {
        return;
    }
    let url = "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";
    let [only] = element.list("type") else { return };
    if only.str_at("code") != Some("http://hl7.org/fhirpath/System.String")
        || tree::extension_text(only, url) == Some("id")
    {
        return;
    }
    each(element, "type", |t| {
        tree::remove_extensions(t, |u| u == url);
        tree::add_extension(t, tree::make_extension(url, ("valueUrl", tree::string("id"))));
    });
}

/// Older snapshots lack the constraint that SimpleQuantity adds to Quantity.
fn fix_simple_quantity(element: &mut Node) {
    let simple = "http://hl7.org/fhir/StructureDefinition/SimpleQuantity";
    let merged = "http://hl7.org/fhir/tools/StructureDefinition/type-profile-constraints";
    let [only] = element.list("type") else { return };
    let mut profiles = tree::primitives(only, "profile");
    let [profile] = profiles.as_mut_slice() else { return };
    let url = profile.text().unwrap_or_default();
    if only.str_at("code") != Some("Quantity")
        || url.split('|').next() != Some(simple)
        || profile.extension(merged).is_some()
    {
        return;
    }
    let full = tree::make_extension(merged, ("valueCode", tree::string("full")));
    tree::add_extension(profile.extra_mut(), full);
    each(element, "type", |t| tree::set_primitives(t, "profile", profiles.clone()));
    if !element.list("constraint").iter().any(|c| c.str_at("key") == Some("sqty-1")) {
        tree::list_mut(element, "constraint").push(tree::with(&[
            ("key", tree::string("sqty-1")),
            ("severity", tree::string("error")),
            ("human", tree::string("The comparator is not used on a SimpleQuantity")),
            ("expression", tree::string("comparator.empty()")),
            ("source", tree::string(simple)),
        ]));
    }
}

/// Corrections that depend on the package a resource comes from.
pub fn fix_registered(node: &mut Node, package: &PackageInfo) {
    let text = |name: &str| node.str_at(name).unwrap_or_default().to_string();
    let (kind, url, version) = (text("resourceType"), text("url"), text("version"));
    if let Some((url, version)) = split_code_system(&url) {
        tree::set_text(node, "url", &url);
        tree::set_text(node, "version", version);
        return;
    }
    if url == "http://hl7.org/fhir/ValueSet/languages" {
        tree::set(node, "experimental", tree::boolean(false));
    }
    if kind != "StructureDefinition" {
        return;
    }
    let name = url.strip_prefix(FHIR_SD).unwrap_or_default();
    if version == "4.0.1" && name == "iso21090-nullFlavor" {
        let null_flavor = "http://terminology.hl7.org/ValueSet/v3-NullFlavor";
        elements(node, |e| rebind(e, &format!("{null_flavor}|4.0.1"), null_flavor));
    }
    if version == "4.0.1" && name == "DeviceUseStatement" {
        let link = |target: &str| format!("[{FHIR_SD}bodySite]({target})");
        let fixed = link("http://hl7.org/fhir/extension-bodysite.html");
        elements(node, |e| replace_text(e, "requirements", &link("null.html"), &fixed));
    }
    if version == "4.0.1" && name == "ServiceRequest" {
        let dead = " and a valueset using LOINC Order codes is available \
                    [here](valueset-diagnostic-requests.html).";
        elements(node, |e| {
            if let Some(binding) = tree::get_mut(e, "binding") {
                replace_text(binding, "description", dead, ".");
            }
        });
    }
    if version == "4.0.1" && node.str_at("type") == Some("Observation") {
        let vital_signs = format!("{FHIR_SD}vitalsigns");
        if url.starts_with(FHIR_SD) && (url == vital_signs || node.str_at("baseDefinition") == Some(&vital_signs)) {
            elements(node, weaken_vital_signs_units);
        }
    }
    if package.id == "hl7.fhir.r2b.core" {
        let id_path = format!("{}.id", node.str_at("type").unwrap_or_default());
        if let Some(snapshot) = tree::get_mut(node, "snapshot") {
            each(snapshot, "element", |e| {
                if has_path(e, &id_path) {
                    tree::set_text(tree::child_mut(e, "base"), "max", "1");
                }
            });
        }
    }
    if package.id == "hl7.fhir.uv.extensions.r4" {
        // R4 has none of these types.
        const LATER: [&str; 5] =
            ["integer64", "CodeableReference", "RatioRange", "Availability", "ExtendedContactDetail"];
        elements(node, |e| {
            let later = |t: &Node| t.str_at("code").is_some_and(|c| LATER.contains(&c));
            if e.list("type").iter().any(later) {
                tree::list_mut(e, "type").retain(|t| !later(t));
            }
        });
    }
    if name == "quantity-confidenceInterval" && package.id.starts_with("hl7.fhir.uv.extensions") {
        fix_nested_extension_url(node, "confidence");
        fix_nested_extension_url(node, "interval");
    }
    if name == "textLink" {
        elements(node, |e| {
            if has_path(e, "Extension") {
                tree::set_text(e, "max", "*");
            }
        });
    }
}

/// Some code systems in an old terminology package have a version in their URL.
pub fn split_code_system(url: &str) -> Option<(String, &str)> {
    let (base, version) = url.split_once('|')?;
    let known = matches!(
        (base.strip_prefix("http://terminology.hl7.org/CodeSystem/")?, version),
        ("v2-0391", "2.6" | "2.4") | ("v2-0360", "2.7" | "2.3.1") | ("v2-0006", "2.1" | "2.4")
    );
    known.then(|| (format!("{base}-{version}"), version))
}

/// The R4 vital signs profile binds components to units that do not suit all of them.
fn weaken_vital_signs_units(element: &mut Node) {
    if !has_path(element, "Observation.component.value[x]") {
        return;
    }
    if let Some(binding) = tree::get_mut(element, "binding") {
        if binding.str_at("valueSet") == Some("http://hl7.org/fhir/ValueSet/ucum-vitals-common|4.0.1") {
            tree::set_text(binding, "strength", "extensible");
        }
    }
}

/// Makes the slice for a nested extension fix its URL.
fn fix_nested_extension_url(node: &mut Node, name: &str) {
    let slice_id = format!("Extension.extension:{name}");
    let url_id = format!("{slice_id}.url");
    let has_id = |e: &Node, id: &str| e.str_at("id") == Some(id);
    if let Some(differential) = tree::get_mut(node, "differential") {
        let list = tree::list_mut(differential, "element");
        if let Some(slice) = list.iter().rposition(|e| has_id(e, &slice_id)) {
            if !list.iter().any(|e| has_id(e, &url_id)) {
                let url = tree::with(&[
                    ("id", tree::string(&url_id)),
                    ("path", tree::string("Extension.extension.url")),
                ]);
                list.insert(slice + 1, url);
            }
        }
    }
    elements(node, |e| {
        if has_id(e, &url_id) && tree::choice(e, "fixed").is_none() {
            tree::set_text(e, "fixedUri", name);
        }
    });
}
