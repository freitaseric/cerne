//! Cerne: a small preemptive kernel for x86_64. See README.md for a tour.
#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod display;
mod drivers;
mod file;
mod fs;
mod ipc;
mod mm;
mod multiboot;
mod pipe;
mod process;
mod sched;
mod sync;
mod syscall;

use abi::{Errno, O_READ, O_WRITE};
use alloc::{boxed::Box, format, string::String, vec};
use sync::SpinLock;
use drivers::{serial, Device};
use file::{Handle, OpenFile};
use multiboot::BootInfo;

/// First Rust code, called by boot.s with interrupts off.
#[no_mangle]
extern "C" fn kernel_main(magic: u32, info: u32) -> ! {
    serial::early_init();
    log!("Cerne kernel {}", env!("CARGO_PKG_VERSION"));
    assert!(magic == 0x2BAD_B002, "not started by a Multiboot loader");
    let boot = unsafe { multiboot::parse(info as u64) };

    arch::segments::init();
    if let Some(fb) = boot.screen {
        if let Err(e) = display::attach(fb) {
            log!("cannot use the boot loader's screen: {e:?}");
        }
    }
    arch::interrupts::init();
    init_memory(&boot);
    arch::enable_write_combining();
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
    // the programs that the boot loader put into memory.
    let mut reserved = [(0, 0); 17];
    reserved[0] = (0, &raw const __bss_end_phys as u64);
    for (r, m) in reserved[1..].iter_mut().zip(&boot.modules[..boot.module_count]) {
        *r = (m.0, m.1);
    }
    for &(start, end) in &boot.ram[..boot.ram_count] {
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

    // Programs first: some of them are drivers.
    mount_memory(&boot).expect("mounting file systems");
    drivers::init(test);
    mount_disk().expect("mounting the disk");
    if test {
        drivers::self_test();
    }

    let program = option("init").unwrap_or("/bin/init");
    let console = |flags| OpenFile::open("/dev/console", flags).ok().map(Handle::File);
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

    for &(start, end, ref name) in &boot.modules[..boot.module_count] {
        // Loaders pass "path arguments"; the program's name is what follows the last slash.
        let name = name.as_str().split(' ').next().unwrap_or("").rsplit('/').next().unwrap_or("");
        let image = unsafe { core::slice::from_raw_parts(mm::phys_to_ptr::<u8>(start), (end - start) as usize) };
        fs::create(&format!("/bin/{name}"), fs::Kind::File)?.write_at(0, image)?;
        mm::frame::release_reserved(start, end);
    }

    Ok(())
}

fn mount_disk() -> Result<(), Errno> {
    for (name, device) in drivers::devices() {
        let Device::Block(disk) = device else { continue };
        match fs::cfs::mount(disk) {
            Ok(root) => {
                fs::create("/disk", fs::Kind::Dir)?;
                fs::mount("/disk", root)?;
                log!("{name} mounted on /disk");
                break;
            }
            Err(Errno::NotFound) => log!("{name}: no known file system, left alone"),
            Err(e) => log!("{name}: cannot mount: {e:?}"),
        }
    }
    Ok(())
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    arch::disable_interrupts();
    serial::log_unlocked(format_args!("KERNEL PANIC: {info}"));
    unsafe { arch::outb(0xF4, 0x12) }; // ends QEMU if its debug device is there
    arch::halt_forever()
}
