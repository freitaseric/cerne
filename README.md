# Cerne

The core of an operating system for 64-bit PCs, written in Rust with no external
crates; only trying out applications on a PC needs some. (*Cerne* is Portuguese
for heartwood, or core. Rename it as you like.)

## Try it

You need [rustup](https://rustup.rs) and QEMU (`qemu-system-x86`), on macOS,
Linux, or in WSL on Windows. The first build downloads the bare-metal Rust target.

    ./run.sh         # the desktop, in a window
    ./run.sh shell   # only a shell, in your terminal. Ctrl-A X quits
    ./run.sh test    # boots several times, runs the tests, uses the desktop
    ./run.sh cd x.iso  # the desktop, with this disc in the CD drive
    ./run.sh iso     # bootable image for GRUB; needs grub-mkrescue and xorriso

The keyboard layout is Brazilian ABNT2; use `KEYMAP=us ./run.sh` for a US one.
Click into the QEMU window to give it the mouse, and press Ctrl+Alt+G to get it
back. Files in `/disk` are kept in `build/disk.img`.

![The desktop with several windows](docs/desktop.png)

## In a virtual machine

`./run.sh iso` makes `build/cerne.iso`. The machine needs 64-bit, BIOS (not
EFI), at least 64 MB of memory, a hard disk and a CD drive that are both **IDE**,
and a **PS/2** mouse. Start it from the .iso. The system itself is not installed:
it always starts from the disc, and `/disk` keeps your files and applications.
On first use, open Apps > Installer, which sets up the empty disk.

Tested with QEMU only.

## Your own applications

    ./app.sh new meu-app       # creates apps/meu-app from a small example
    ./app.sh run meu-app       # a window on this computer
    ./app.sh dev meu-app       # the same, reloaded whenever you save the code
    ./app.sh test meu-app
    ./app.sh package meu-app   # build/meu-app-0.1.0.cerne and build/meu-app.iso

A `.cerne` file is a package, much like an `.msi` on Windows: it describes the
application and contains it, and the system's installer does the work. Packages
cannot run code of their own during installation.

To get it into a virtual machine, insert `build/meu-app.iso` into the CD drive
while Cerne is running. In Files, open `cdrom` and then the package. The wizard
shows the license (`license.txt`, if the application has one), options and
progress. It can update, repair and remove, too. `C` in Files copies the package
to `/disk`, where it can be opened later.

Programs go to `/disk/apps`, their data to `/disk/data`. An update is written next
to the old version, which stays in use until the new one is complete, even if the
power fails. Packages have a checksum against damage but no signature: nothing
proves who made them.

Applications are written with **Seiva** (`seiva/`), a declarative library in the
style of Jetpack Compose: a function describes the window for the current state,
and runs again when the state changes.

```rust
fn content(ui: &mut Ui) {
    let clicks = ui.remember(|| 0);
    ui.column(Modifier::new().padding(16).gap(12), |ui| {
        ui.text(format!("Cliques: {}", clicks.get()));
        ui.button("Somar", move || clicks.update(|c| *c += 1));
    });
}
```

| Compose | Seiva |
|---|---|
| `@Composable fun` | a function that takes `&mut Ui` |
| `remember { mutableStateOf(x) }` | `ui.remember(\|\| x)`, then `get`, `set`, `update` |
| `Column`, `Row`, `Box`, `Spacer` | `column`, `row`, `stack`, `spacer` |
| `Text`, `Button`, `Checkbox`, `TextField` | `text`, `button`, `checkbox`, `text_field` |
| `verticalScroll` | `scroll_column` |
| `LazyColumn` | `list`, with rows of one height |
| `TextFieldState` | `Document`, shown by `text_area` |
| `BoxWithConstraints` | `ui.window_size()` |
| `key(id) { }` | `ui.key(id, \|ui\| ...)` |
| `LaunchedEffect(key) { }` | `ui.launched_effect(key, \|\| ...)`, without coroutines |
| a loop with `delay` | `ui.every(ms, \|\| ...)` |

The same source runs on Cerne, Linux, Windows and macOS. There is no Android,
iOS or web support. Text is set in JetBrains Mono, smoothed, in
multiples of one size. On macOS the window is drawn at twice the density;
`SEIVA_SCALE` overrides that. `apps/tarefas` is a complete example with saved data and a
test; `apps/vitrine` shows everything below.

**Components**, besides those above: buttons (`tonal_button`, `text_button`,
`fab`), `chip`, `switch`, `radio`, `slider`, `progress`, `spinner`, `card`,
`grid`, `list_item`, `top_bar`, `tabs`, `nav_bar`, `dialog`, `snackbar`, `image`.
`ask` is a dialog with answers to choose from, `prompt` one that asks for a text.

**Text.** Fields and text areas have selection, clipboard and undo by
themselves. The application keeps what is in a `text_area` as a
`State<Document>`, which can `find`, `select`, `insert` and `undo`; its `version`
tells whether there is something to save. Lines are not wrapped.

**Menus and keys.** `ui.menu("File", |m| m.item("Save", "Ctrl+S", save))` declares a
menu, and `ui.shortcut("F5", reload)` a key without one. For items such as Copy,
`seiva::edit(Edit::Copy)` acts on the text that has the keyboard.
`Modifier::context_menu` opens a menu with the right mouse button. What has the
keyboard gets keys first, and while a dialog is open nothing else does. The
desktop shows no menu bar yet, nor does the window on a PC; the keys work anyway.

**Lists.** `ui.list` composes only the rows in view, so any number will do. The
application keeps which one is selected; `on_double_click`, `on_key` and
`context_menu` of its modifier are for opening it.

**Windows.** With `min_size: (w, h)` in `app!` the user can change the size. The
desktop does not offer that yet. `ui.window_title` changes the title,
`ui.on_close` is asked instead of closing (end with `seiva::quit()`), and
`ui.on_settings_changed` tells of new system settings.

**Looks.** `ui.set_theme` takes `Theme::LIGHT` or `Theme::DARK` (Material
Design 3), `Theme::CERNE` (the default, like the desktop) or one of your own.
`Modifier` has `radius`, `elevation` and `offset`, and `ui.canvas` hands you
the pixels of an element.

**Animation.** `ui.animate(target, ms)` moves a value smoothly, `animate_with`
takes a curve from `easing` or your own, and `ui.frame_ms()` redraws at about
60 frames a second for anything else. Drawing is in software.

**Hot reload.** With `./app.sh dev`, on Linux or macOS, the window stays open
while the application behind it is rebuilt and replaced. State declared with
`ui.saved("name", ...)` is carried over, as long as its name and type stay the
same; other state, such as that of `remember`, the keyboard focus and scroll
positions, starts again. There is no hot reload on Cerne itself.

## Structure

    programs (user/)            desktop, applications, sh, drivers (ide, ps2)
      | int 0x80, defined in abi/
    syscall.rs                  checks every argument
      |
    process.rs  sched.rs        file.rs -> fs/        names, files, cfs on disk
    ELF loader  scheduler       ipc.rs     |          messages between processes
      |                         drivers/              PCI, matching, resources
    mm/   frames -> page tables -> heap, stacks, user memory
    arch/ boot, interrupts, context switch: everything x86-specific

A good reading order: `main.rs`, `arch/boot.s`, `mm/`, `sched.rs`, `syscall.rs`,
`drivers/mod.rs`, `fs/mod.rs`.

## Main decisions

| Area | Decision |
|---|---|
| Kernel type | Hybrid: disk, keyboard and mouse drivers and the desktop are processes; the serial console, timer and file systems are in the kernel |
| Isolation | One address space per process. No page is both writable and executable. Kernel code is read-only |
| User pointers | Never followed directly. The kernel checks the process's page tables, then uses its own mapping |
| Memory | Pages are allocated on first touch, under a limit per process |
| Scheduling | The task with the least weighted CPU time runs next; 250 ticks a second; kernel code can be preempted too |
| New processes | `spawn(path, args)`, not `fork` + `exec` |
| Drivers | `matches` + `probe`. Ports are claimed exclusively; a failed probe is rolled back |
| Driver failures | A driver process that crashes, hangs or answers nonsense is restarted, and its request repeated, up to 3 times |
| Messages | Synchronous request and answer, copied by the kernel, 32 KiB at most, with time limits |
| Limits | 32 MiB, 64 open files and 32 children per process (`sched.rs`, `limits`) |

## Desktop

`desktop` owns the screen and is a program like any other. A window is a piece
of shared memory: the application draws into it and sends a message to have it
shown. Events come back through a pipe. If the desktop crashes, `init` starts it
again, but open applications end with it. The protocol is `abi::gui`; `user::ui`
has the drawing functions. `calculator.rs` is a good first example.

- Editor: Ctrl+S save, Ctrl+O open, Ctrl+N new. UTF-8 text up to 1 MiB.
- Windows: drag the title bar, Alt+Tab switches, Alt+F4 closes.
- Files: Enter opens, Backspace goes up, Del deletes.

## Drivers

Every driver implements `Driver`: `matches` recognizes the device, and `probe`
claims its ports and registers devices, which show up in `/dev`.

**As a process** (`ide.rs` and `ps2.rs`, each in `drivers/` and in `user/src/bin/`): `probe` starts a
`Service` with a program, ports and interrupt lines. The CPU refuses it every
other port. A disk driver answers the requests defined in `abi::block`. They must
be safe to repeat, because after a crash the kernel sends them again. Try it:
`cat /sys/devices` shows the driver's pid; `kill` it and keep using the disk.

**In the kernel** (`drivers/virtual_devices.rs`, `serial.rs`): less work and
faster, but a panic there stops the system.

What isolation costs: in the emulator, disk writes take two to three times as
long as with the same driver inside the kernel.

## What it does not do yet

- **One CPU core.** The locks in `sync.rs` depend on this.
- Which program drives which device is compiled into the kernel. New kinds
  of driver process need some code in the kernel.
- Driver processes get ports and interrupts, but no device memory and no DMA.
  DMA would need an IOMMU to keep the isolation.
- 4 GiB of RAM and 32-bit port-based PCI devices at most. No ACPI, USB, NVMe,
  AHCI (SATA), network or sound. Keyboard and mouse have to be PS/2, or USB
  that the BIOS presents as PS/2.
- No graphics acceleration. The resolution is fixed at boot. Windows cannot be
  resized. Only applications made with Seiva have text selection, undo and the
  clipboard; the included Editor and Terminal do not. The font covers Western
  European languages only.
- No users or file permissions, so any program can `kill` any other.
  Any program,
  installed ones included, can read `/dev/input` (what is typed) and all files.
  No signals or threads.
- The disk format has no journal or repair tool, files stop at about 4 MiB, and
  every write waits for the disk, which is safe but slow.
- If the kernel itself runs out of heap memory, it panics.

A disk is formatted only if it begins with the marker `CERNEFMT`, which
`run.sh` writes to new images. Any other unknown disk is left alone.

## Origin and license

The initial version was written with AI (Claude, by Anthropic) at the request of
Eric Freitas Sampaio. Released under the [MIT license](LICENSE),
except for the fonts in `font/`: Spleen by Frederic Cambus
([BSD-2-Clause](font/LICENSE-spleen)) and, for Seiva, JetBrains Mono
([OFL](font/LICENSE-jetbrains-mono)), made into bitmaps by `tools/font.py`.
