//! `ecl-compile EXPRESSION` (or the expression on standard input): the ValueSet it compiles to.
use std::io::Read;

fn main() {
    let mut args = std::env::args().skip(1);
    let text = match args.next() {
        Some(t) => t,
        None => {
            let mut s = String::new();
            if std::io::stdin().read_to_string(&mut s).is_err() {
                eprintln!("usage: ecl-compile EXPRESSION");
                std::process::exit(2);
            }
            s
        }
    };
    match ecl_compile::compile(&text) {
        Ok(vs) => println!("{}", serde_json::to_string_pretty(&vs).unwrap()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
