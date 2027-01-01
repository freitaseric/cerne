//! Runs on the developer's computer: pack <application directory> <program> <output directory>
//!
//! Writes <id>-<version>.cerne, the package, and <id>.iso, a CD image with it.
use std::{env, fs, path::Path, process::exit};

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [app, program, out] = &args[..] else { return Err("usage: pack <app dir> <program> <output dir>".into()) };
    let (manifest, license, out) = (Path::new(app).join("cerne.txt"), Path::new(app).join("license.txt"), Path::new(out));
    let fail = |p: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", p.display());

    let text = fs::read_to_string(&manifest).map_err(|e| fail(&manifest, &e))?;
    let manifest = package::Manifest::parse(&text).map_err(|e| fail(&manifest, &e))?;
    let license = if license.exists() { fs::read_to_string(&license).map_err(|e| fail(&license, &e))? } else { String::new() };
    let program = fs::read(program).map_err(|e| fail(Path::new(program), &e))?;
    let data = package::build(&manifest, &license, &program)?;
    let disc = package::iso::build(&data);
    for (name, data) in [(manifest.file_name(), data), (format!("{}.iso", manifest.id), disc)] {
        let path = out.join(name);
        fs::write(&path, &data).map_err(|e| fail(&path, &e))?;
        println!("{}: {} KiB", path.display(), data.len().div_ceil(1024));
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        exit(1);
    }
}
