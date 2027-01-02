//! Runs on the developer's computer: pack <application directory> <program> <output directory>
//!
//! Writes <id>-<version>.cerne, the signed package, and <id>.iso, a CD image with
//! it. The publisher's secret key is in the file $CERNE_KEY, or else in
//! ~/.config/cerne/publisher.key. It is made if it is not there.
use package::ed25519::{self, Key};
use std::{env, fs, io, io::Read, io::Write, path::Path, path::PathBuf, process::exit};

fn fail(p: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", p.display())
}

fn key_file() -> Result<PathBuf, String> {
    let set = |name| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    set("CERNE_KEY")
        .or_else(|| {
            let config = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
            Some(config.join("cerne/publisher.key"))
        })
        .ok_or_else(|| "No home directory. Set CERNE_KEY to a file for your key.".into())
}

/// Write a file that only this user can read.
fn write_secret(path: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Make a key, unless the file is there by now.
fn make_key(path: &Path) -> io::Result<()> {
    let mut secret: Key = [0; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut secret)?;
    fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
    let mut new = path.as_os_str().to_owned();
    new.push(format!(".{}", std::process::id()));
    let new = Path::new(&new);
    // Under its name only when complete, and never in place of another key: that
    // could not be replaced.
    let made = write_secret(new, &format!("{}\n", package::hex(&secret))).and_then(|_| fs::hard_link(new, path));
    let _ = fs::remove_file(new);
    match made {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Ok(()) => {
            println!("Made your publisher key: {}", path.display());
            println!("Keep it secret, and keep a copy: without it you cannot update what you have published.");
            Ok(())
        }
        other => other,
    }
}

fn secret_key() -> Result<Key, String> {
    let path = key_file()?;
    if !path.exists() {
        make_key(&path).map_err(|e| fail(&path, e))?;
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::mode(&fs::metadata(&path).map_err(|e| fail(&path, e))?) & 0o077 != 0 {
        return Err(fail(&path, "other users of this computer may read this key. Change that: chmod 600"));
    }
    let text = fs::read_to_string(&path).map_err(|e| fail(&path, e))?;
    let key = package::bytes_from_hex(text.trim()).and_then(|k| k.try_into().ok());
    key.ok_or_else(|| fail(&path, "this is not a key: it should have 64 hexadecimal digits"))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [app, program, out] = &args[..] else { return Err("usage: pack <app dir> <program> <output dir>".into()) };
    let (manifest, license, out) = (Path::new(app).join("cerne.txt"), Path::new(app).join("license.txt"), Path::new(out));

    let text = fs::read_to_string(&manifest).map_err(|e| fail(&manifest, e))?;
    let manifest = package::Manifest::parse(&text).map_err(|e| fail(&manifest, e))?;
    let license = if license.exists() { fs::read_to_string(&license).map_err(|e| fail(&license, e))? } else { String::new() };
    let program = fs::read(program).map_err(|e| fail(Path::new(program), e))?;
    let secret = secret_key()?;
    let data = package::build(&manifest, &license, &program, &secret)?;
    let disc = package::iso::build(&data);
    for (name, data) in [(manifest.file_name(), data), (format!("{}.iso", manifest.id), disc)] {
        let path = out.join(name);
        fs::write(&path, &data).map_err(|e| fail(&path, e))?;
        println!("{}: {} KiB", path.display(), data.len().div_ceil(1024));
    }
    println!("Signed. The installer shows this key: {}", package::fingerprint(&ed25519::public_key(&secret)));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        exit(1);
    }
}
