//! Compiles each VCL expression of a JSON array (a file, or stdin) and writes one JSON line
//! per expression: `{"ok":true,"vs":...}` or `{"ok":false,"message":...,"position":...}`.
//! With `--time N`, compiles each expression N times and adds the best time in nanoseconds.
use std::io::Read;

fn main() {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut repeat = 0u32;
    while let Some(a) = args.next() {
        if a == "--time" {
            repeat = args.next().and_then(|n| n.parse().ok()).unwrap_or(1000);
        } else {
            path = Some(a);
        }
    }
    let mut text = String::new();
    match path {
        Some(p) => text = std::fs::read_to_string(p).expect("read the corpus"),
        None => {
            std::io::stdin()
                .read_to_string(&mut text)
                .expect("read stdin");
        }
    }
    let exprs: Vec<String> = serde_json::from_str(&text).expect("a JSON array of strings");
    for e in &exprs {
        let mut line = match fhirsmith_next::vcl::compile(e) {
            Ok(vs) => serde_json::json!({"ok": true, "vs": vs.to_json()}),
            Err(x) => {
                serde_json::json!({"ok": false, "message": x.to_string(), "position": x.position})
            }
        };
        if repeat > 0 {
            let mut best = u128::MAX;
            for _ in 0..repeat {
                let t = std::time::Instant::now();
                let r = fhirsmith_next::vcl::compile(std::hint::black_box(e));
                std::hint::black_box(&r);
                best = best.min(t.elapsed().as_nanos());
            }
            line["ns"] = serde_json::json!(best);
        }
        println!("{line}");
    }
}
