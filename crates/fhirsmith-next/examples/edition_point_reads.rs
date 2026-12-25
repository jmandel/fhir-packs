//! Time point reads on edition files, without HTTP: `$lookup` facts (`Edition::lookup`),
//! membership (`Edition::matches`, is-a the concept's first listed parent) and subsumption.
//!
//!     cargo run --release --example edition_point_reads -- CODES_FILE FILE...
//!
//! CODES_FILE: one code per line. Each file is read once to warm the page cache, then every
//! code 5 times; prints the median microseconds per call of each kind.
use fhirsmith_next::edition::Edition;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let codes: Vec<String> = std::fs::read_to_string(args.next().expect("CODES_FILE"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_owned())
        .collect();
    for path in args {
        let ed = Edition::open(std::path::Path::new(&path)).unwrap();
        let parent = ed
            .lookup(&codes[0])
            .unwrap()
            .and_then(|f| {
                f["property"]
                    .as_array()?
                    .iter()
                    .find(|p| p["code"] == "parent")?["valueCode"]
                    .as_str()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| codes[0].clone());
        let filter = serde_json::json!({"property":"concept","op":"is-a","value":parent});
        let run = |what: &str, f: &mut dyn FnMut(&str)| {
            for c in &codes {
                f(c);
            }
            let mut times = Vec::with_capacity(codes.len());
            for c in &codes {
                let mut best = f64::MAX;
                for _ in 0..5 {
                    let t = Instant::now();
                    f(c);
                    best = best.min(t.elapsed().as_secs_f64() * 1e6);
                }
                times.push(best);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "{}\t{}\t{what}\tmedian {:.1} us\t90th {:.1} us",
                ed.format_name(),
                path,
                times[times.len() / 2],
                times[times.len() * 9 / 10]
            );
        };
        run("lookup", &mut |c| {
            ed.lookup(c).unwrap();
        });
        run("is-a membership", &mut |c| {
            ed.matches(c, std::slice::from_ref(&filter)).unwrap();
        });
        run("subsumes", &mut |c| {
            ed.subsumption(c, &parent).ok();
        });
    }
}
