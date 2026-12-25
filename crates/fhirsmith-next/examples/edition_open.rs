//! Time `Edition::open` on edition files: `cargo run --release --example edition_open -- FILE...`
//! Each file is opened once to warm the page cache, then 20 times; prints the format read and
//! the fastest and median open.
use fhirsmith_next::edition::Edition;
use std::time::Instant;

fn main() {
    for path in std::env::args().skip(1) {
        let path = std::path::PathBuf::from(path);
        let first = Instant::now();
        let edition = Edition::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let first = first.elapsed();
        let format = edition.format_name();
        drop(edition);
        let mut times: Vec<f64> = (0..20)
            .map(|_| {
                let t = Instant::now();
                drop(Edition::open(&path).unwrap());
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "{}\t{format}\tfirst {:.2} ms\tmin {:.2} ms\tmedian {:.2} ms",
            path.display(),
            first.as_secs_f64() * 1000.0,
            times[0],
            times[times.len() / 2]
        );
    }
}
