//! Runs on the developer's computer: pack <manifest> <program> <output.iso>
use std::{env, fs, process::exit};

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [manifest, program, output] = &args[..] else { return Err("usage: pack <manifest> <program> <output.iso>".into()) };
    let text = fs::read_to_string(manifest).map_err(|e| format!("{manifest}: {e}"))?;
    let manifest = package::Manifest::parse(&text).map_err(|e| format!("{manifest}: {e}"))?;
    let program = fs::read(program).map_err(|e| format!("{program}: {e}"))?;
    let data = package::build(&manifest, &program)?;
    fs::write(output, package::iso::build(&data)).map_err(|e| format!("{output}: {e}"))?;
    println!("{output}: {} {}, {} KiB", manifest.name, manifest.version, data.len().div_ceil(1024));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        exit(1);
    }
}
