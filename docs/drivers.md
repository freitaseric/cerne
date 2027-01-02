# Writing a driver for a PCI device

A driver is a program in `system/` and one line in a table. The kernel finds the
device, starts the program, restarts it when it dies, and connects it to the rest
of the system. `system/edu/` is a small complete one, with its test.

## 1. The line

In `kernel/src/drivers/table.rs`:

```rust
PciDriver { name: "nvme", class: 0x01_08_02, models: &[], kind: Kind::Block },
```

- `name`: the program is `/bin/<name>`, so its folder is `system/<name>/`. Without
  the program, the device is left alone. `nvme`, `ahci`, `usb` (xHCI), `ethernet`
  (e1000e) and `audio` (HDA) already have a line.
- `class`: PCI class, subclass and interface.
- `models`: `(vendor, device)` pairs, or empty for every device of the class.
- `kind`: what the kernel does with it.

| Kind | The driver | The system gets |
|---|---|---|
| `Block` | answers `abi::block`; must be safe to repeat | `/dev/disk1`..., with the first free number |
| `Input` | writes `InputEvent`s with `try_write(DRIVER_EVENTS_FD, ...)` | the same `/dev/input` as PS/2 |
| `Server("net")` | answers requests from programs | a server `dev:net0`, `dev:net1`... |

One process runs per device. Two controllers mean two processes.

## 2. The program

Copy `Cargo.toml` and `build.rs` from `system/edu/`, and change the name. A disk
driver can leave the requests to `serve_disks` and implement the trait `Disks`, as
`system/nvme/` does. Written out, one that handles one request at a time looks
like this:

```rust
#![no_std]
#![no_main]
extern crate alloc;
use user::driver::{answer, next, Device, Dma, Event};
use user::*;

entry!(main);

fn main(args: &str) -> i64 {
    let device = Device::new(args);
    let r = device.registers(0).unwrap(); // memory BAR 0
    r.write32(0x14, 0); // 1. stop the device and wait until it has stopped
    while r.read32(0x1C) & 1 != 0 {
        sleep_ms(1);
    }
    let queue = Dma::new(1).unwrap(); // 2. only then ask for memory: 1 page
    r.write64(0x28, queue.address(0));

    let mut buf = alloc::vec![0; MAX_MESSAGE];
    let mut m = message(0, [0; 3], &mut buf, 0);
    loop {
        match next(&mut m, 1000) {
            Event::Request(token) => {
                let [unit, _sector, count] = m.args;
                let _ = match m.op {
                    block::INFO => answer(token, Ok([if unit == 0 { 2048 } else { 0 }, 0, 0]), &[]),
                    block::READ => answer(token, Ok([0; 3]), &buf[..count as usize * 512]),
                    block::WRITE => answer(token, Ok([count, 0, 0]), &[]),
                    block::FLUSH => answer(token, Ok([0; 3]), &[]),
                    _ => answer(token, Err(Errno::Invalid), &[]),
                };
            }
            Event::Interrupt => {} // look at the device, acknowledge
            Event::Timeout => {}   // look too: a lost interrupt does no harm then
        }
    }
}
```

## 3. Rules

1. **Reset the device before the first `Dma::new`.** That call turns on the
   device's access to memory (bus mastering). A device that still runs, left so
   by the firmware or by an instance that was killed, would then write to memory
   that belongs to others by now. The kernel cannot check this.
2. **Interrupts by message also start with the first `Dma::new`**, because they
   are writes to memory. Before that, poll.
3. **Get DMA memory once, at the start, and copy.** The kernel keeps every piece
   whose address was given out until the process ends, even after `close`. This
   also holds for memory that came from another program in a message.
4. Only one page of 4 KiB is contiguous for the device. Use `address(offset)` for
   each page. Addresses are below 4 GiB today; program the upper half anyway.
5. Be ready to die at any point. Nothing is saved between instances.
6. A `Block` driver must answer within 15 seconds, or it is killed and the request
   repeated; in test mode 1.5. Its units are 0 to 31 (`block::UNITS`): a disk
   must have the same one in every instance, or data ends up on the wrong disk.
   So do not move the others up when one cannot be used. After 5 failures in a
   row without an answered request, the kernel gives up.
7. When the computer is turned off or restarted, a `Block` driver gets one last
   request, `block::STOP`: flush every disk and stop the controller. Whoever does
   not know it may answer with an error, like the example above.
8. Print only if something is wrong. The driver starts beside the first programs,
   and its text would end up in the middle of theirs.

## 4. Functions in `user::driver`

- `Device::new(args)`: `registers(bar)`, `model()`, and `is_test()`, which is true
  when the tests run and may ask it to misbehave.
- `Registers`: `read8` to `read64` and `write8` to `write64` at byte offsets.
  Uncached, in order, never outside the BAR.
- `Dma::new(pages)`: `address(offset)`, `read::<T>` and `write` for what the device
  may change, `load` and `store` to copy bytes.
- `next(&mut message, timeout_ms)`: waits for an interrupt and for requests at the
  same time. A request can be answered later: keep its token.
- `answer(token, Ok([a, b, c]) or Err(e), data)`.
- `serve_disks(&device, disks)`: answers the requests of `abi::block` with a type
  that implements `Disks`, and fails on purpose when the tests ask for it.

To wait for the device in the middle of a request, use
`wait_interrupt(DRIVER_FD, timeout_ms)`; further requests stay in line.
Each device has one interrupt. With MSI-X, it is entry 0 of the table, so direct
all causes there. MSI is preferred if the device has both.

To wait for other descriptors as well, call `wait_interrupt(DRIVER_FD, 0)` and
`receive(DRIVER_FD, &mut m, 0)` first, and `poll` only if both find nothing.
`DRIVER_FD` is ready for a request and for an interrupt.

## 5. Programs that use a `Server`

`connect("dev:net0")`, then `call`. Only the kernel can register `dev:` names.
When the driver restarts, calls fail with `PeerGone`; connect again, which fails
with `NotFound` for a moment. The name then leads to the new instance.

`abi::net` describes the messages of network cards. `system/ethernet/` is such a
driver, and its `src/test.rs` a client. `abi::audio` has those of sound cards, for
which programs use `user::audio`. `system/audio/` serves several programs at once,
and notices when one ends.

## 6. Tests

`tests/features/<name>.py` starts QEMU with the device:
`Machine(disk, "init=/bin/sh", "-device", "edu")`. For disks, `tests/disks.py` has
the whole self-test on a PC without an IDE disk. Kill the driver in the
middle of its work (`kill <name>` in the shell) and check the data and the free
memory afterwards, as `tests/features/drivers.py` and `system/edu/src/test.rs` do.

What the kernel does is in `kernel/src/drivers/pci.rs` (`Function`) and
`service.rs`.
