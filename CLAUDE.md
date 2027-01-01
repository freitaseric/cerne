# Cerne

A hobby operating system for x86_64 PCs in Rust: kernel, desktop, applications,
and Seiva, a declarative UI library. README.md explains the design; read the
part about what you are going to change first.

Talk to the user in Portuguese. Code, comments, commits and the README are in
English; `apps/` is in Portuguese.

## Commands

- `cargo build --release` builds the system for the bare-metal target, which
  `.cargo/config.toml` makes the default.
- `./run.sh test` is the whole suite: about 6 minutes. It ends with
  `all boots passed`. Run it before saying that a change works.
- Faster, while working:
  - library tests: `cargo test --lib --tests -p seiva -p package --target <host>`.
    Without `--target`, tests fail to build. `rustc -vV` shows the host.
  - only the desktop or the installer: `./run.sh _desktop`, `./run.sh _install`.
    They need a fresh `build/desktop.img` or package; see `test)` in run.sh.
- `./run.sh` opens a window and `./run.sh shell` waits for input. Do not run
  these yourself; to look at the screen, use `tests/qemu.py`, which can type,
  click and take screenshots.
- `./app.sh run <id>` opens an application in a window on the host.

## Rules that are easy to break

- One CPU. Locks rely on it: a `SpinLock` turns interrupts off, its holder must
  not block, and dropping files or memory under one can deadlock.
- User pointers are used only through `UserMemory`, never directly.
- Kernel and programs share `abi/`. Change both sides, and test bad arguments in
  `user/src/bin/selftest.rs`.
- Structs in `abi` that the kernel copies out must have no implicit padding.
- Requests to driver processes may be repeated after a crash, so they must be
  safe to repeat.
- A disk is formatted only if it is empty or carries the marker. Keep it so.
- The kernel has no external crates. Only Seiva's PC window uses one.
- Process numbers in `tests/desktop.py` and window positions in `tests/` depend
  on the order in which things start.

## Git

Work on a branch and open a pull request to `main`. Ask before pushing. Never
commit `build/` or `target/`.
