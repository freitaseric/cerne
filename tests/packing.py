"""Makes packages for the tests, signed with keys made for them: never with the
developer's own, and in a folder of their own."""
import os, shutil, subprocess


def package(id, folder, key="publisher", **environment):
    """Package an application from apps/ as its developer would. Returns what
    that prints."""
    environment = {"CERNE_KEY": f"{folder}/{key}.key"} | environment
    return subprocess.run(["./app.sh", "package", id, folder], env=os.environ | environment, check=True,
                          stdout=subprocess.PIPE, text=True).stdout


def variant(version, folder, key="publisher", size=0):
    """Another version of Tarefas, with a program of at least this size. Returns
    the disc with it; the package is next to it."""
    out = f"{folder}/{version}-{key}"
    os.makedirs(out, exist_ok=True)
    shutil.copy("apps/tarefas/license.txt", out)
    with open("apps/tarefas/cerne.txt") as old, open(f"{out}/cerne.txt", "w") as new:
        text = old.read()
        assert "version = 1.0.0\n" in text
        new.write(text.replace("version = 1.0.0\n", f"version = {version}\n"))
    with open("target/x86_64-unknown-none/release/tarefas", "rb") as old, open(f"{out}/program", "wb") as new:
        new.write(old.read().ljust(size, b"\x5a"))
    lines = subprocess.run([os.environ.get("RUSTC", "rustc"), "-vV"], check=True, stdout=subprocess.PIPE, text=True).stdout
    host = lines.split("host: ")[1].split("\n")[0]
    subprocess.run([os.environ.get("CARGO", "cargo"), "run", "-q", "--release", "-p", "pack", "--target", host, "--", out, f"{out}/program", out],
                   env=os.environ | {"CERNE_KEY": f"{folder}/{key}.key"}, check=True, stdout=subprocess.DEVNULL)
    return f"{out}/tarefas.iso"
