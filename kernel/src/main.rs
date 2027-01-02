//! Cerne: a small preemptive kernel for x86_64. See README.md for a tour.
#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod display;
mod drivers;
mod file;
mod fs;
mod install;
mod ipc;
mod mm;
mod multiboot;
mod pipe;
mod process;
mod sched;
mod sync;
mod syscall;

use abi::{Errno, O_READ, O_WRITE};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use boot::Module;
use sync::{Mutex, SpinLock};
use drivers::{partition, serial, BlockDevice, Device};
use file::{Handle, OpenFile};
use multiboot::BootInfo;

/// First Rust code, called by boot.s with interrupts off.
#[no_mangle]
extern "C" fn kernel_main(magic: u32, info: u32) -> ! {
    serial::early_init();
    log!("Cerne kernel {}", env!("CARGO_PKG_VERSION"));
    let boot = match magic {
        0x2BAD_B002 => unsafe { multiboot::parse(info as u64) },
        boot::MAGIC => unsafe { multiboot::from_loader(info as u64) },
        _ => panic!("started by an unknown loader, or by another version of ours"),
    };

    arch::segments::init();
    if let Some(fb) = boot.screen {
        if let Err(e) = display::attach(fb) {
            log!("cannot use the boot loader's screen: {e:?}");
        }
    }
    arch::interrupts::init();
    init_memory(&boot);
    arch::enable_write_combining();
    if let Some(rsdp) = boot.rsdp {
        log!("ACPI: root pointer at {rsdp:#x}");
    }
    let (smep, smap) = arch::enable_user_page_protection();
    log!("cpu: SMEP {smep}, SMAP {smap}");

    sched::init();
    let boot = Box::into_raw(Box::new(boot));
    sched::spawn("kernel", start_system, boot as u64, None, vec![], vec![]).expect("first thread");
    sched::idle()
}

fn init_memory(boot: &BootInfo) {
    extern "C" {
        static __bss_end_phys: u8;
    }
    // Everything below the end of the kernel, including the BIOS area, plus
    // the files that the boot loader put into memory.
    let mut reserved = [(0, 0); boot::MAX_MODULES + 3];
    reserved[0] = (0, &raw const __bss_end_phys as u64);
    let files = boot.modules[..boot.module_count].iter().map(|m| (m.start, m.end));
    let files = files.chain([boot.kernel_file, boot.loader_file].map(|[start, end]| (start, end)));
    reserved[1..].iter_mut().zip(files).for_each(|(r, f)| *r = f);
    for &[start, end] in &boot.ram[..boot.ram_count] {
        mm::frame::add_region(start, end, &reserved);
    }
    mm::paging::init();
    let (free, total) = mm::frame::stats();
    log!("memory: {} MiB usable, {} MiB free", total / 256, free / 256);
    fs::ramfs::set_budget(total * mm::PAGE as usize / 4);
}

/// The rest of startup, in a task of its own because drivers may sleep.
/// Afterwards this task adopts and collects orphaned processes.
extern "C" fn start_system(boot: u64) -> ! {
    let boot = unsafe { Box::from_raw(boot as *mut BootInfo) };
    let options = boot.command_line.as_str();
    *OPTIONS.lock() = options.into();
    let option = |key: &str| options.split(' ').find_map(|o| o.strip_prefix(key)?.strip_prefix('='));

    let test = options.split(' ').any(|o| o == "selftest");

    install::init(&boot);
    // Programs first: some of them are drivers.
    mount_memory(&boot).expect("mounting file systems");
    drivers::init(test);
    mount_disk(&boot.partition).expect("mounting the disk");
    if test {
        drivers::self_test();
    }

    let program = option("init").unwrap_or("/bin/init");
    // Without a serial port, output goes nowhere. Leaving the descriptors
    // unused would be worse: the next file a program opens would get them, and
    // with them everything it prints.
    let console = |flags| {
        let file = OpenFile::open("/dev/console", flags).or_else(|_| OpenFile::open("/dev/null", flags));
        file.ok().map(Handle::File)
    };
    let files = vec![console(O_READ), console(O_WRITE), console(O_WRITE)];
    log!("starting {program}");
    let init = process::spawn(program, b"", files).unwrap_or_else(|e| panic!("cannot start {program}: {e:?}"));

    let code = loop {
        if let Ok((pid, code)) = sched::wait(None) {
            if pid == init {
                break code;
            }
        }
    };
    log!("{program} exited with code {code}; system stopped");
    if option("exit") == Some("qemu") {
        // QEMU's debug device ends the emulator with status 2 * value + 1.
        unsafe { arch::outb(0xF4, if code == 0 { 0x10 } else { 0x11 }) };
    }
    arch::halt_forever()
}

static OPTIONS: SpinLock<String> = SpinLock::new(String::new());
/// The kernel's command line, as /sys/options.
pub fn options() -> String {
    OPTIONS.lock().clone() + "\n"
}

fn mount_memory(boot: &BootInfo) -> Result<(), Errno> {
    fs::mount("/", fs::ramfs::new())?;
    for (dir, root) in [("/dev", fs::devfs::new()), ("/sys", fs::sysfs::new())] {
        fs::create(dir, fs::Kind::Dir)?;
        fs::mount(dir, root)?;
    }
    for dir in ["/bin", "/tmp"] {
        fs::create(dir, fs::Kind::Dir)?;
    }

    for &Module { start, end, ref name } in &boot.modules[..boot.module_count] {
        // Loaders pass "path arguments"; the program's name is what follows the last slash.
        let name = name.as_str().split(' ').next().unwrap_or("").rsplit('/').next().unwrap_or("");
        let image = unsafe { core::slice::from_raw_parts(mm::phys_to_ptr::<u8>(start), (end - start) as usize) };
        fs::create(&format!("/bin/{name}"), fs::Kind::File)?.write_at(0, image)?;
        if !install::keeps_modules() {
            mm::frame::release_reserved(start, end);
        }
    }

    Ok(())
}

/// Use the first disk with our file system as /disk: a partition of it or, if it
/// has no partition table, all of it. The disk that the system was started from,
/// which has the partition `started`, is the first one to try.
fn mount_disk(started: &[u8; 16]) -> Result<(), Errno> {
    if install::is_medium() {
        log!("started from the installation medium; all disks are left alone");
        return Ok(());
    }
    let mut disks = Vec::new();
    for (name, device) in drivers::devices() {
        let Device::Block(disk) = device else { continue };
        if disk.is_removable() {
            continue;
        }
        match partition::list(&*disk) {
            Ok(parts) => disks.push((name, disk, parts)),
            Err(e) => log!("{name}: cannot read: {e:?}"),
        }
    }
    disks.sort_by_key(|(_, _, parts)| !parts.iter().flatten().any(|p| p.id == *started));
    for (name, disk, parts) in disks {
        let volumes: Vec<Arc<dyn BlockDevice>> = match parts {
            None => vec![disk],
            Some(parts) => {
                let ours = parts.iter().filter(|p| p.kind == esp::gpt::CERNE);
                ours.map(|p| partition::Partition::new(disk.clone(), p.first, p.sectors) as _).collect()
            }
        };
        if volumes.is_empty() {
            log!("{name}: no partition of ours, left alone");
        }
        for volume in volumes {
            match fs::cfs::mount(volume) {
                Ok(root) => return attach_disk(&name, root),
                Err(Errno::NotFound) => log!("{name}: no known file system, left alone"),
                Err(e) => log!("{name}: cannot mount: {e:?}"),
            }
        }
    }
    Ok(())
}
fn attach_disk(name: &str, root: Arc<dyn fs::Node>) -> Result<(), Errno> {
    fs::create("/disk", fs::Kind::Dir)?;
    fs::mount("/disk", root)?;
    log!("{name} mounted on /disk");
    Ok(())
}

/// Format a disk at the user's request, if nothing is on it. For those with
/// something on them, there is only `install`.
pub fn prepare_disk(name: &str) -> Result<(), Errno> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock();
    if install::is_medium() {
        return Err(Errno::Denied);
    }
    let Some(Device::Block(disk)) = drivers::device(name) else { return Err(Errno::NotFound) };
    if disk.is_removable() {
        return Err(Errno::Denied);
    }
    if fs::resolve("/disk").is_ok() {
        return Err(Errno::Exists);
    }
    // Partition tables and file systems of any kind leave traces at the start.
    let mut part = vec![0; 32 << 10];
    for i in 0..32 {
        let at = (i * part.len() / drivers::SECTOR) as u64;
        if at + (part.len() / drivers::SECTOR) as u64 > disk.sectors() {
            break;
        }
        disk.read(at, &mut part)?;
        if part.iter().any(|&b| b != 0) {
            return Err(Errno::Exists);
        }
    }
    disk.write(0, &fs::cfs::marker())?;
    attach_disk(name, fs::cfs::mount(disk)?)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch::disable_interrupts();
    serial::log_unlocked(format_args!("KERNEL PANIC: {info}"));
    unsafe { arch::outb(0xF4, 0x12) }; // ends QEMU if its debug device is there
    arch::halt_forever()
}
