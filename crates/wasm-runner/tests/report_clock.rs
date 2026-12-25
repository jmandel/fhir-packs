// Separate process: the ABI clock is global within one engine instance.
use fhir_validator::{
    context::Context,
    element::Format,
    json,
    package::Package,
    terminology::{NoServer, Terminology, parameters::Parameters},
    validator::{Validator, advisor::Standard},
};
use fhir_wasm_sqlite_runner::wasm_set_clock;
use std::{rc::Rc, sync::Arc};

#[test]
fn repeated_reports_read_the_current_clock() {
    let mut core = Package::default();
    core.info.version = "5.0.0".into();
    let mut context = Context::new(Arc::new(core));
    for name in ["First", "Second"] {
        let sd = format!(
            r#"{{
            "resourceType":"StructureDefinition",
            "url":"http://hl7.org/fhir/StructureDefinition/{name}",
            "type":"{name}","kind":"resource","derivation":"specialization",
            "snapshot":{{"element":[{{"id":"{name}","path":"{name}"}},
            {{"id":"{name}.name","path":"{name}.name","max":"1","type":[{{"code":"string"}}]}}]}}
        }}"#
        );
        context.add_resource(json::parse(&sd).unwrap()).unwrap();
    }
    let context = Arc::new(context);
    let tx = Terminology::new(
        context.clone(),
        Arc::new(NoServer),
        Arc::default(),
        Parameters::default(),
    );
    let validator = Validator::new(
        context,
        tx,
        Default::default(),
        Rc::new(Standard::default()),
        None,
    );
    for (name, epoch, recent) in [
        ("First", 1750000000, true),
        ("Second", 1500000000, false),
        ("First", 1750000000, true),
    ] {
        wasm_set_clock(epoch);
        validator.reset_report();
        let source = format!(r#"{{"resourceType":"{name}"}}"#);
        let profile = validator.find_profile(name, None).unwrap();
        validator
            .validate_source(&source, Format::Json, &[profile])
            .unwrap();
        let tree = validator
            .parse_source(&source, Format::Json, None)
            .unwrap()
            .0
            .unwrap();
        assert_eq!(
            validator.satisfies(&tree, "today() > @2020-01-01").unwrap(),
            recent
        );
    }
}
