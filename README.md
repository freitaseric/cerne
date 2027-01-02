# Cerne

The core of an operating system for 64-bit PCs, written in Rust with no external
crates; only trying out applications on a PC needs some. (*Cerne* is Portuguese
for heartwood, or core. Rename it as you like.)

## Try it

You need [rustup](https://rustup.rs) and QEMU (`qemu-system-x86`), on macOS,
Linux, or in WSL on Windows. The first build downloads two more Rust targets.

    ./run.sh         # the desktop, in a window
    ./run.sh shell   # only a shell, in your terminal. Ctrl-A X quits
    ./run.sh test    # boots several times, runs the tests, uses the desktop
    ./run.sh cd x.iso  # the desktop, with this disc in the CD drive
    ./run.sh uefi    # the desktop, started by UEFI firmware as on a real PC
    ./run.sh image   # the medium to install from, on a PC with UEFI
    ./run.sh iso     # bootable image for GRUB; needs grub-mkrescue and xorriso

The keyboard layout is Brazilian ABNT2; use `KEYMAP=us ./run.sh` for a US one.
Click into the QEMU window to give it the mouse, and press Ctrl+Alt+G to get it
back. Files in `/disk` are kept in `build/disk.img`.

![The desktop with several windows](docs/desktop.png)

## In a virtual machine

`./run.sh iso` makes `build/cerne.iso`. The machine needs 64-bit, BIOS (not
EFI), at least 64 MB of memory, a hard disk that is **IDE**, **SATA** (AHCI) or
**NVMe**, a CD drive that is **IDE** or **SATA**, and a mouse that is **PS/2** or
on a **USB 3** (xHCI) controller. Start it from the .iso. This way the system is
not installed: it always starts from the disc, and `/disk` keeps your files and
applications. On first use, open Applications > Installer in the Dock, which sets
up the empty disk. To install the system itself, the machine needs UEFI; see below.

Tested with QEMU only.

## Started by UEFI

`./run.sh uefi` writes the image of a disk, `build/disk-boot.img`, and starts it
with the UEFI firmware that comes with QEMU (on Linux, install OVMF). No GRUB is
involved: `boot/` is our own loader. The disk has a GUID partition table with one
FAT32 partition, which `esp/` writes:

    EFI/BOOT/BOOTX64.EFI   the loader
    cerne/kernel
    cerne/options.txt      the kernel's command line
    cerne/bin/             every file in here becomes a program in /bin

The loader keeps the resolution that the firmware chose, unless the system cannot
use it: it needs 32-bit RGB pixels, at most 4 million of them, below 4 GiB. If
something is wrong, it says so on the screen.

### Installing it on a disk

`./run.sh image` makes `build/cerne.img`, the installation medium. It is the image
of a whole disk: write it to a USB stick as it is, or give it to a virtual machine
with UEFI as a second disk. Started from there, open Applications > Install Cerne
(`system/setup/`). It takes a whole disk of at least 322 MiB, on IDE, SATA or NVMe,
and **erases everything on it**, an older Cerne with its files included. You have to
type the disk's name first. Until then nothing is written to any disk: started from
the medium, the system does not even mount one, so there is no `/disk`.

The kernel does the work (`install.rs`), and refuses it unless it was started from
the medium, which the option `medium` in `cerne/options.txt` tells it. Secure Boot
has to be off. The disk gets a GUID partition table with two partitions:

- 256 MiB of FAT32 with the files above, without the option `medium`. That is room
  for several copies of the system.
- The rest for `/disk`. The kernel finds it by its type, and prefers the one on the
  disk that it was started from.

The old partition tables are erased first, and the new ones written last, after
everything else was read back and compared. So a disk starts a complete system or,
after a power cut in between, none; then install again.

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
power fails.

**Signatures.** Every package is signed with the key of its publisher (Ed25519,
written here; the format is in `package/src/lib.rs`). `./app.sh package` makes your
key on first use, in `~/.config/cerne/publisher.key` or the file `CERNE_KEY`
names. Keep it secret, and keep a copy: without it you cannot update what you have
published.

The installer refuses packages that are not signed or were changed afterwards.
Before installing, it shows the publisher's name and the beginning of the key. Anyone
can write any name into a package, so the key is what counts: the installer
remembers it, and refuses an update signed with another one, unless you remove the
installed version first. No key is trusted from the start, not even for the
examples in `apps/`. The key of an application installed by an older version of
Cerne, without a signature, is that of its next update. Installed programs are not
checked again when they start.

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
iOS or web support. On macOS the window is drawn at twice the density;
`SEIVA_SCALE` overrides that. `apps/tarefas` is a complete example with saved data and a
test; `apps/vitrine` shows everything below.

**Components**, besides those above: buttons (`tonal_button`, `text_button`,
`fab`), `chip`, `switch`, `radio`, `slider`, `progress`, `spinner`, `card`,
`grid`, `list_item`, `top_bar`, `tabs`, `nav_bar`, `dialog`, `snackbar`, `image`,
`icon`, `symbol`.
`ask` is a dialog with answers to choose from, `prompt` one that asks for a text.

**Text.** Fields and text areas have selection, clipboard and undo by
themselves. The application keeps what is in a `text_area` as a
`State<Document>`, which can `find`, `select`, `insert` and `undo`; its `version`
tells whether there is something to save. Lines are not wrapped.

**Text styles.** `title`, `heading`, `text` and `caption`, or
`Modifier::style(style::STRONG)` for others, also of a field. Letters have
different widths; `mono()` makes them all equal, for code. `one_line()` cuts what
is too long and ends it with "…". `style::BODY.width("text")` measures.

**Pictures.** `Image::from_png` reads a PNG file, and `seiva::picture` writes
one. Color profiles and gamma are ignored. `ui.icon` has the icons of the
system's programs, `ui.symbol` small signs such as `Symbol::Search` in the color
of text; `vitrine` shows all of them.

**Menus and keys.** `ui.menu("File", |m| m.item("Save", "Ctrl+S", save))` declares a
menu, and `ui.shortcut("F5", reload)` a key without one. For items such as Copy,
`seiva::edit(Edit::Copy)` acts on the text that has the keyboard.
`Modifier::context_menu` opens a menu with the right mouse button. What has the
keyboard gets keys first, and while a dialog is open nothing else does. The
window on a PC shows no menus; the keys work anyway.

**Lists.** `ui.list` composes only the rows in view, so any number will do. The
application keeps which one is selected; `on_double_click`, `on_key` and
`context_menu` of its modifier are for opening it.

**Windows.** With `min_size: (w, h)` in `app!` the user can change the size.
`ui.window_title` changes the title, `ui.on_close` is asked instead of closing
(end with `seiva::quit()`), and `ui.on_settings_changed` tells of new system
settings.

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
    process.rs  sched.rs        file.rs -> fs/        names, files, disks (format in cfs/)
    ELF loader  scheduler       ipc.rs     |          messages between processes
      |                         drivers/              PCI, matching, resources
    mm/   frames -> page tables -> heap, stacks, user memory
    arch/ boot, interrupts, context switch: everything x86-specific
      |
    boot/                       UEFI loader, and what it tells the kernel

A good reading order: `main.rs`, `arch/boot.s`, `mm/`, `sched.rs`, `syscall.rs`,
`drivers/mod.rs`, `fs/mod.rs`.

## Main decisions

| Area | Decision |
|---|---|
| Starting | By our own UEFI loader, or by any Multiboot 1 loader such as GRUB or QEMU's `-kernel`. Both end in `boot.s` and fill in the same `BootInfo` |
| Kernel type | Hybrid: disk, keyboard, mouse and network drivers, TCP/IP and the desktop are processes; the serial console, timer and file systems are in the kernel |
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
- Windows: drag the title bar to move them, or to the left or right side of the
  screen to fill that half. Its buttons close, minimize and zoom; a double click
  zooms, too. Alt+Tab switches, Alt+F4 closes.
- Edges and corners can be dragged if the program allows it. Of those included,
  only the terminal does so far.
- Dock: a click starts a program, brings its windows to the front, or restores one
  that was minimized. A dot marks those that are open. The right button offers to
  keep a program there, to open it once more and to quit it. Each process has its
  own icon. Applications, at the end, lists all programs. What is kept in the Dock
  is remembered in `/disk/data/desktop/dock`. If there is a PNG file
  `icon.png` next to an installed program, that is its icon; packages cannot
  bring one yet.
- Menu bar: the active program's menus, which it sends with `Window::set_menus`,
  after one that every program has. Ctrl+F2 opens the menus for the keyboard:
  arrows, Enter, Esc.
- To shut down or restart, open the Cerne menu. All windows are asked to close
  first, so programs can ask about unsaved work. Whoever does not want to wait for
  them chooses the same once more.
- Files: Enter opens, Backspace goes up, Del deletes.

## Drivers

Every driver implements `Driver`: `matches` recognizes the device, and `probe`
claims its ports and registers devices, which show up in `/dev`.

**As a process** (`ide.rs` and `ps2.rs`, each in `drivers/` and in `user/src/bin/`): `probe` starts a
`Service` with a program, ports and interrupt lines. The CPU refuses it every
other port. A disk driver answers the requests defined in `abi::block`. They must
be safe to repeat, because after a crash the kernel sends them again. Try it:
`cat /sys/devices` shows the driver's pid; `kill` it and keep using the disk.

**As a process, for a PCI device**: one line in `drivers/table.rs` and a program
in `system/`, such as `nvme`, `usb` or `audio`. It gets the device's registers as memory,
DMA, and interrupts by message (MSI). `docs/drivers.md` explains how to write one,
with an example. When such a driver ends, the kernel first cuts the device off
from memory, and only then frees the pages it was using. But without an IOMMU, a
faulty driver can still have its device write anywhere while it runs.

**In the kernel** (`drivers/virtual_devices.rs`, `serial.rs`): less work and
faster, but a panic there stops the system.

What isolation costs: in the emulator, disk writes take two to three times as
long as with the same driver inside the kernel.

## Turning off

The system ends with `init`, or when a program of the system asks for it with the
call `Power`; `power.rs` has what follows. All programs are ended. Files are on the
disk by then, since every change is before its call returns. Then each disk driver
gets one request, `block::STOP`, to empty the disk's own cache and to stop the
controller, and all drivers end for good. Every step has a time limit.

What turns the computer off is in the firmware's tables. `acpi/` reads them, and
trusts nothing in them. It does not run the code that they contain, so a computer
that needs this for turning off stays on, and the screen says that it can be turned
off by hand. Restarting has several other ways if the tables name none.

With `exit=qemu` among the kernel's options, as in the tests, turning off ends QEMU
with a status that tells whether `init` was successful.

## Network

`net/` has the protocols: ARP, IPv4, ICMP echo, UDP, TCP, DHCP and DNS. It knows
neither a clock nor a card, so that its tests can connect two of them on your
computer through a network that loses, repeats, reorders and damages packets.
`system/net/` is the program that `init` starts to connect it with the driver and
with programs. Connections survive when the driver ends and starts again; if
the server itself ends, they are lost.

Programs use `user::network`: `TcpStream`, `TcpListener`, `UdpSocket`, `resolve`.
Every wait has a time limit, and `poll` can wait for sockets and windows together.
A program can have 16 sockets, all together 52. The messages are in
`abi::sockets`. 127.0.0.1 works without a card, too.

The address comes from DHCP only. Packets that arrive in fragments are dropped.
On processors without a random number generator (before about 2012), sequence
numbers and the like are only as hard to guess as the exact time of the start.

## What it does not do yet

- **One CPU core.** The locks in `sync.rs` depend on this.
- Which program drives which device is compiled into the kernel.
- A driver that uses DMA is less isolated than others: there is no support for
  an IOMMU, which would confine its device.
- 4 GiB of RAM at most. Disks need sectors of 512 bytes.
- Of ACPI, only turning off and restarting. No sleep, battery or orderly end when
  somebody presses the power button.
- Sound plays only through cards of the kind Intel HD Audio, on loudspeakers,
  headphones or the line output. No recording, and nothing over HDMI or USB.
- Only a few of Intel's wired network cards work. Those built into most recent
  Intel PCs, such as the I219, are not among them. No Wi-Fi, IPv6 or encryption
  (TLS). Any program can use the network.
- USB is for keyboards, mice and hubs only, and needs an xHCI controller, as PCs
  have had since about 2015. Older ones work if the BIOS presents the keyboard
  and mouse as PS/2. Tablets and touchpads that report positions are ignored.
- No graphics acceleration. The resolution is fixed at boot. Only
  applications made with Seiva have text selection, undo and the clipboard; the
  included Editor and Terminal do not. The font covers Western European
  languages only.
- No users or file permissions, so any program can `kill` any other.
  Any program,
  installed ones included, can read `/dev/input` (what is typed) and all files.
  No signals or threads.
- There is no repair tool for damaged disks, files stop at 4 GiB, and every
  write waits for the disk, which is safe but slow.
- If the kernel itself runs out of heap memory, it panics.

## Disks

`cfs/` has the format of `/disk` and its logic, apart from the kernel, so that
its tests can run on your computer and cut the power after every single write.
Changes to names, sizes and the like go through a journal: after a power cut,
each has happened completely or not at all. `rename` replaces a file in one such
step, which is the way to save safely: write a new file, then give it the old
one's name. What a program was told is written stays written. A write that was
still going on can be cut short; over existing contents, it can leave them partly
old and partly new.

Disks made by versions without a journal (`CERNEFS1`) get one when they are
mounted, and older versions cannot read them afterwards. If such a disk is full,
it can be read and files can be deleted, and it gets the journal once there are
256 KiB free.

A disk that is in use for something else is erased only by installing the system
on it: started from the installation medium, and with the disk's name typed by you.
Everywhere else, a disk is formatted only if it begins with the marker `CERNEFMT`,
which `run.sh` writes to new images, or if it is empty and you set it up in the
Installer. Any other unknown disk is left alone.

## Origin and license

The initial version was written with AI (Claude, by Anthropic) at the request of
Eric Freitas Sampaio. Released under the [MIT license](LICENSE),
except for the fonts in `font/`: Spleen by Frederic Cambus
([BSD-2-Clause](font/LICENSE-spleen)) for the kernel's text, and Inter
([OFL](font/LICENSE-inter)) and JetBrains Mono ([OFL](font/LICENSE-jetbrains-mono))
for everything else. `tools/font.py` takes the outlines of the characters we
need from the original files.
