# Cerne

A hobby operating system for x86_64 PCs in Rust: kernel, desktop, applications,
and Seiva, a declarative UI library. README.md explains the design; read the
part about what you are going to change first.

Talk to the user in Portuguese. Code, comments, commits and the README are in
English; `apps/` is in Portuguese.

## Commands

- `cargo build --release` builds the system for the bare-metal target, which
  `.cargo/config.toml` makes the default.
- `./run.sh test` is the whole suite: 2 to 3 minutes, as its parts run
  side by side. It ends with `all boots passed`. Run it before saying that a
  change works. Details are in `build/test-<part>.log`.
- Faster, while working:
  - library tests: `cargo test --lib --tests -p seiva -p package -p cfs --target <host>`.
    Without `--target`, tests fail to build. `rustc -vV` shows the host.
  - only the desktop or the installer: `./run.sh _desktop`, `./run.sh _install`
    (after `./app.sh package tarefas`). One of `tests/features/`:
    `./run.sh test <name>`.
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
- A disk is formatted only if it is empty or carries the marker. The one exception
  is `kernel/src/install.rs`: started from the installation medium, it may erase
  the disk whose name the user has typed. Keep it so.
- The kernel has no external crates. Only Seiva's PC window uses one.
- Tests find windows, buttons and processes by name (`tests/qemu.py`). Do not
  rely on positions or process numbers.
- A new program is a folder in `system/` with the same name as its package. It
  gets into `/bin` by itself.

## Git

Work on a branch and open a pull request to `main`. Ask before pushing. Never
commit `build/` or `target/`.
