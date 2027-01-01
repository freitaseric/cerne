# Cerne

The core of an operating system for 64-bit PCs, written in Rust with no external
crates. (*Cerne* is Portuguese for heartwood, or core. Rename it as you like.)

## Try it

You need [rustup](https://rustup.rs) and QEMU (`qemu-system-x86`), on Linux or
in WSL on Windows. The first build downloads the bare-metal Rust target.

    ./run.sh         # a shell in your terminal; type help. Ctrl-A X quits
    ./run.sh test    # boots twice, runs the tests, checks the disk kept its data
    ./run.sh iso     # bootable image for GRUB; needs grub-mkrescue and xorriso

## Structure

    programs (user/)            sh, selftest
      | int 0x80, defined in abi/
    syscall.rs                  checks every argument
      |
    process.rs  sched.rs        file.rs -> fs/        names, files, cfs on disk
    ELF loader  scheduler                  |
      |                         drivers/              PCI, matching, resources
    mm/   frames -> page tables -> heap, stacks, user memory
    arch/ boot, interrupts, context switch: everything x86-specific

A good reading order: `main.rs`, `arch/boot.s`, `mm/`, `sched.rs`, `syscall.rs`,
`drivers/mod.rs`, `fs/mod.rs`.

## Main decisions

| Area | Decision |
|---|---|
| Kernel type | Monolithic: drivers run inside the kernel, so a driver bug can crash it |
| Isolation | One address space per process. No page is both writable and executable. Kernel code is read-only |
| User pointers | Never followed directly. The kernel checks the process's page tables, then uses its own mapping |
| Memory | Pages are allocated on first touch, under a limit per process |
| Scheduling | The task with the least weighted CPU time runs next; 250 ticks a second; kernel code can be preempted too |
| New processes | `spawn(path, args)`, not `fork` + `exec` |
| Drivers | `matches` + `probe`. Ports are claimed exclusively; a failed probe is rolled back |
| Limits | 16 MiB, 16 open files and 32 children per process (`sched.rs`, `limits`) |

## Adding a driver

Implement `Driver` in a file under `drivers/`: `matches` recognizes the device,
and `probe` claims ports, attaches interrupt handlers and calls `add_device`
with a `BlockDevice` or `CharDevice`. Register it in `drivers::init`. It then
shows up in `/dev` and `/sys/devices`. `virtual_devices.rs` is the shortest
example, `ide.rs` a real one.

## What it does not do yet

- **One CPU core.** The locks in `sync.rs` depend on this.
- Drivers are compiled in; they cannot be loaded from files or unloaded.
- 4 GiB of RAM and 32-bit port-based PCI devices at most. No ACPI, USB, NVMe,
  AHCI (SATA), network, keyboard or screen: the console is the serial port.
- No users or file permissions, no signals or `kill`, no threads, pipes or
  shared memory.
- The disk format has no journal or repair tool, files stop at about 4 MiB, and
  every write waits for the disk, which is safe but slow.
- If the kernel itself runs out of heap memory, it panics.

A disk is formatted only if it begins with the marker `CERNEFMT`, which
`run.sh` writes to new images. Any other unknown disk is left alone.

## Origin and license

The initial version was written with AI (Claude, by Anthropic) at the request of
Eric Freitas Sampaio. Released under the [MIT license](LICENSE).
