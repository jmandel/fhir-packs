use std::{
    env,
    fs::{File, OpenOptions},
    io::BufReader,
};
fn main() -> std::io::Result<()> {
    let args: Vec<_> = env::args().collect();
    let src = BufReader::new(File::open(&args[1])?);
    let dest = OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&args[2])?;
    let result = pack_trust::sqz::write(src, dest, args[3].parse().unwrap())?;
    println!("{}", serde_json::to_string(&result).unwrap());
    Ok(())
}
