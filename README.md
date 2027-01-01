# Cerne

The core of an operating system for 64-bit PCs, written in Rust with no external
crates. (*Cerne* is Portuguese for heartwood, or core. Rename it as you like.)

## Try it

You need [rustup](https://rustup.rs) and QEMU (`qemu-system-x86`), on Linux or
in WSL on Windows. The first build downloads the bare-metal Rust target.

    ./run.sh         # the desktop, in a window
    ./run.sh shell   # only a shell, in your terminal. Ctrl-A X quits
    ./run.sh test    # boots several times, runs the tests, uses the desktop
    ./run.sh iso     # bootable image for GRUB; needs grub-mkrescue and xorriso

The keyboard layout is Brazilian ABNT2; use `KEYMAP=us ./run.sh` for a US one.
Click into the QEMU window to give it the mouse, and press Ctrl+Alt+G to get it
back. Files in `/disk` are kept in `build/disk.img`.

![The desktop with several windows](docs/desktop.png)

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
  resized, and there is no clipboard, undo or text selection. The font covers
  Western European languages only.
- No users or file permissions, so any program can `kill` any other.
  Any program
  can also read `/dev/input`, that is, what is typed.
  No signals or threads.
- The disk format has no journal or repair tool, files stop at about 4 MiB, and
  every write waits for the disk, which is safe but slow.
- If the kernel itself runs out of heap memory, it panics.

A disk is formatted only if it begins with the marker `CERNEFMT`, which
`run.sh` writes to new images. Any other unknown disk is left alone.

## Origin and license

The initial version was written with AI (Claude, by Anthropic) at the request of
Eric Freitas Sampaio. Released under the [MIT license](LICENSE),
except for the font in `font/`, which is Spleen by Frederic Cambus
([BSD-2-Clause](font/LICENSE-spleen)).
