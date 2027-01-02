//! The boot loader: a UEFI application that puts the kernel and all programs
//! into memory and hands the machine over. The firmware starts it as
//! \EFI\BOOT\BOOTX64.EFI; lib.rs says where it finds the rest.
//!
//! Errors are panics. They appear on the screen.
#![no_std]
#![no_main]

mod uefi;

use boot::{Handoff, Module, Text, MAX_MODULES, MAX_REGIONS};
use core::arch::{asm, global_asm};
use core::ffi::c_void;
use core::fmt::{self, Write};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use uefi::*;

const PAGE: u64 = 4096;
/// The kernel uses only this much for now.
const MAX_PHYS: u64 = 4 << 30;
/// More pixels than this do not fit into the memory of the desktop.
const MAX_PIXELS: u32 = 4 << 20;

static IMAGE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static SYSTEM: AtomicPtr<SystemTable> = AtomicPtr::new(null_mut());

fn system() -> &'static SystemTable {
    unsafe { &*SYSTEM.load(Relaxed) }
}
fn services() -> &'static BootServices {
    unsafe { &*system().boot }
}

/// Text on the screen, and wherever else the firmware shows its own
struct Console;
impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.encode_utf16() {
            let text = if c == b'\n' as u16 { [b'\r' as u16, c, 0] } else { [c, 0, 0] };
            unsafe { ((*system().con_out).output)(system().con_out, text.as_ptr()) };
        }
        Ok(())
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Console, "\nCerne cannot start: {}\nPress a key to go back to the firmware.", info.message());
    unsafe {
        let s = services();
        let mut which = 0;
        if system().con_in.is_null() || failed((s.wait_for_event)(1, &(*system().con_in).key_pressed, &mut which)) {
            (s.stall)(60_000_000);
        }
        (s.exit)(IMAGE.load(Relaxed), LOAD_ERROR, 0, null());
    }
    loop {}
}

fn check(status: Status, what: fmt::Arguments) {
    if failed(status) {
        panic!("{what} (UEFI error {})", status & 0xFFFF);
    }
}

/// Zeroed memory below 4 GiB. It stays clear of everything below `floor`, which
/// the kernel is going to cover.
fn allocate(size: u64, kind: u32, floor: u64) -> u64 {
    loop {
        let mut at = MAX_PHYS - 1;
        let pages = size.div_ceil(PAGE).max(1);
        let status = unsafe { (services().allocate_pages)(ANY_PAGES_BELOW, kind, pages as usize, &mut at) };
        check(status, format_args!("There is not enough memory for {} KiB", size / 1024));
        // What is in the way stays allocated, so the next try gets another place.
        if at >= floor {
            unsafe { (at as *mut u8).write_bytes(0, (pages * PAGE) as usize) };
            return at;
        }
    }
}

/// The partition that the loader itself was read from
fn boot_device(image: Handle) -> Handle {
    let mut loaded = null_mut();
    unsafe {
        let status = (services().handle_protocol)(image, &LOADED_IMAGE, &mut loaded);
        check(status, format_args!("Cannot find the boot device"));
        (*(loaded as *const LoadedImage)).device
    }
}

/// The id of a partition in a GUID partition table, zeros for anything else
fn partition_id(device: Handle) -> [u8; 16] {
    let mut found = null_mut();
    unsafe {
        if failed((services().handle_protocol)(device, &DEVICE_PATH, &mut found)) {
            return [0; 16];
        }
        let mut at = found as *const u8;
        loop {
            let node = (at as *const PathNode).read_unaligned();
            if node.kind[0] == END || (node.length as usize) < size_of::<PathNode>() {
                return [0; 16];
            }
            if node.kind == PARTITION {
                let p = (at.add(size_of::<PathNode>()) as *const PartitionNode).read_unaligned();
                return if p.id_kind == 2 { p.id } else { [0; 16] };
            }
            at = at.add(node.length as usize);
        }
    }
}

struct Node(*mut File);
impl Node {
    fn root(device: Handle) -> Self {
        let (mut fs, mut root) = (null_mut(), null_mut());
        unsafe {
            let s = services();
            check((s.handle_protocol)(device, &FILE_SYSTEM, &mut fs), format_args!("Cannot find the boot partition"));
            let fs = fs as *mut FileSystem;
            check(((*fs).open_volume)(fs, &mut root), format_args!("Cannot read the boot partition"));
        }
        Self(root)
    }
    fn open(&self, path: &str) -> Self {
        let (mut name, mut node) = ([0u16; 300], null_mut());
        for (to, c) in name[..299].iter_mut().zip(path.encode_utf16()) {
            *to = if c == b'/' as u16 { b'\\' as u16 } else { c };
        }
        check(unsafe { ((*self.0).open)(self.0, &mut node, name.as_ptr(), READ, 0) }, format_args!("Cannot open {path}"));
        Self(node)
    }
    fn read(&self, to: *mut u8, mut size: usize, path: &str) -> usize {
        check(unsafe { ((*self.0).read)(self.0, &mut size, to) }, format_args!("Cannot read {path}"));
        size
    }
    /// A whole file as (start, end)
    fn load(&self, path: &str, floor: u64) -> (u64, u64) {
        let file = self.open(path);
        let mut size = 0;
        unsafe {
            // This position means the end of the file.
            let status = ((*file.0).set_position)(file.0, u64::MAX) | ((*file.0).position)(file.0, &mut size);
            check(status | ((*file.0).set_position)(file.0, 0), format_args!("Cannot read {path}"));
        }
        let start = allocate(size, LOADER_DATA, floor);
        let (mut at, end) = (start, start + size);
        while at < end {
            // Some firmware fails at many megabytes at a time.
            match file.read(at as *mut u8, (end - at).min(1 << 20) as usize, path) {
                0 => panic!("{path} ends early"),
                n => at += n as u64,
            }
        }
        (start, end)
    }
}

fn bytes((start, end): (u64, u64)) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(start as *const u8, (end - start) as usize) }
}

/// The kernel as it has to be in memory, still somewhere else
struct Kernel {
    /// The file itself
    file: [u64; 2],
    image: u64,
    start: u64,
    end: u64,
    entry: u64,
}

impl Kernel {
    fn load(root: &Node) -> Self {
        let (at, file_end) = root.load(boot::KERNEL, 0);
        let file = bytes((at, file_end));
        let bad = || -> ! { panic!("{} is damaged", boot::KERNEL) };
        let number = |at: u64, size: usize| -> u64 {
            let Some(b) = (at as usize).checked_add(size).and_then(|end| file.get(at as usize..end)) else { bad() };
            b.iter().rev().fold(0, |v, &b| v << 8 | b as u64)
        };
        // A 64-bit ELF program for x86-64
        if number(0, 4) != 0x464C_457F || number(4, 1) != 2 || number(18, 2) != 62 {
            bad();
        }
        let header = |i| number(32, 8) + i * number(54, 2);
        let segments = || (0..number(56, 2)).map(header).filter(|&h| number(h, 4) == 1 && number(h + 40, 8) > 0);
        // (physical address, size in memory)
        let place = |h: u64| (number(h + 24, 8), number(h + 40, 8));
        let start = segments().map(|h| place(h).0).min().unwrap_or(0);
        let end = segments().map(|h| place(h).0.saturating_add(place(h).1)).max().unwrap_or(0);
        if start < 1 << 20 || end > MAX_PHYS {
            bad();
        }
        let image = allocate(end - start, LOADER_DATA, end);
        for h in segments() {
            let (offset, size) = (number(h + 8, 8), number(h + 32, 8));
            let Some(data) = offset.checked_add(size).and_then(|end| file.get(offset as usize..end as usize)) else { bad() };
            if size > place(h).1 {
                bad();
            }
            unsafe { ((image + place(h).0 - start) as *mut u8).copy_from_nonoverlapping(data.as_ptr(), data.len()) };
        }
        Self { file: [at, file_end], image, start, end, entry: number(24, 8) }
    }
}

fn load_programs(root: &Node, info: &mut Handoff, floor: u64) {
    let directory = root.open(boot::PROGRAMS);
    loop {
        let mut entry: FileInfo = unsafe { core::mem::zeroed() };
        if directory.read(&raw mut entry as *mut u8, size_of::<FileInfo>(), boot::PROGRAMS) == 0 {
            break;
        }
        // Hidden files are what a Mac leaves on every disk.
        if entry.attributes & DIRECTORY != 0 || entry.name[0] == b'.' as u16 {
            continue;
        }
        let mut path = Text::EMPTY;
        let name = char::decode_utf16(entry.name).map_while(|c| c.ok().filter(|&c| c != '\0'));
        for c in boot::PROGRAMS.chars().chain(['/']).chain(name) {
            if !c.is_ascii() || !path.push(c as u8) {
                panic!("A file in {} has an unusable name", boot::PROGRAMS);
            }
        }
        if info.module_count == MAX_MODULES as u64 {
            panic!("More than {MAX_MODULES} files in {}", boot::PROGRAMS);
        }
        let (start, end) = root.load(path.as_str(), floor);
        info.modules[info.module_count as usize] = Module { start, end, name: path };
        info.module_count += 1;
    }
}

/// Pixels that the kernel can use: 32 bits, 0x00RRGGBB
fn is_supported(mode: &ModeInfo) -> bool {
    let rgb = mode.format == 1 || mode.format == 2 && mode.masks[..3] == [0xFF0000, 0xFF00, 0xFF];
    rgb && mode.width.saturating_mul(mode.height) <= MAX_PIXELS
}

/// Keep what the firmware chose, which is usually the screen's own resolution.
/// If the system cannot use that, take the largest it can.
fn choose_screen(info: &mut Handoff) -> Result<(), &'static str> {
    let mut found = null_mut();
    // shortcut: only the first screen, until somebody has a PC where it is the wrong one
    if failed(unsafe { (services().locate_protocol)(&GRAPHICS, null(), &mut found) }) {
        return Err("the firmware offers none");
    }
    let graphics = found as *mut Graphics;
    unsafe {
        let now = &*(*(*graphics).mode).info;
        if !is_supported(now) || now.width < 1024 || now.height < 720 {
            let modes = (0..(*(*graphics).mode).count).filter_map(|i| {
                let (mut size, mut mode) = (0, null());
                let status = ((*graphics).query_mode)(graphics, i, &mut size, &mut mode);
                (!failed(status) && is_supported(&*mode)).then(|| ((*mode).width * (*mode).height, i))
            });
            let Some((_, best)) = modes.max() else { return Err("it has no mode with 32-bit RGB pixels") };
            if best != (*(*graphics).mode).current && failed(((*graphics).set_mode)(graphics, best)) {
                return Err("its mode cannot be changed");
            }
        }
        let mode = &*(*graphics).mode;
        // shortcut: nothing above 4 GiB, until the kernel can map it (feature 15 of docs/plano.md)
        if mode.framebuffer == 0 || mode.framebuffer.saturating_add(mode.framebuffer_size as u64) > MAX_PHYS {
            return Err("its memory is above 4 GiB");
        }
        let now = &*mode.info;
        info.screen = mode.framebuffer;
        (info.width, info.height, info.stride) = (now.width, now.height, now.stride);
    }
    Ok(())
}

fn find_acpi() -> u64 {
    let tables = unsafe { core::slice::from_raw_parts(system().tables, system().table_count) };
    let find = |guid| tables.iter().find(|t| t.guid == guid).map(|t| t.address);
    find(ACPI_2).or_else(|| find(ACPI_1)).unwrap_or(0)
}

/// Fill in `info.ram`, sorted and joined, from the firmware's memory map.
fn list_ram(info: &mut Handoff, map: &[u8], descriptor: usize) {
    let all = || map.chunks_exact(descriptor).map(|d| unsafe { (d.as_ptr() as *const MemoryDescriptor).read_unaligned() });
    let (mut count, mut from) = (0, 0);
    while let Some(d) = all().filter(|d| d.is_usable() && (from..MAX_PHYS).contains(&d.start)).min_by_key(|d| d.start) {
        let end = d.start.saturating_add(d.pages.saturating_mul(PAGE)).min(MAX_PHYS);
        if count > 0 && info.ram[count - 1][1] == d.start {
            info.ram[count - 1][1] = end;
        } else if count < MAX_REGIONS {
            info.ram[count] = [d.start, end];
            count += 1;
        }
        from = d.start + 1;
    }
    info.ram_count = count as u64;
}

/// Take the machine from the firmware. Afterwards none of its services work.
fn exit_boot_services(image: Handle, info: &mut Handoff, kernel: &Kernel) {
    const SIZE: usize = 128 << 10;
    let map = allocate(SIZE as u64, LOADER_DATA, kernel.end) as *mut u8;
    // Reading the map can change it, and then the key is refused.
    for _ in 0..8 {
        let (mut size, mut key, mut descriptor, mut version) = (SIZE, 0, 0, 0);
        let status = unsafe { (services().get_memory_map)(&mut size, map, &mut key, &mut descriptor, &mut version) };
        check(status, format_args!("Cannot read the memory map"));
        list_ram(info, unsafe { core::slice::from_raw_parts(map, size) }, descriptor);
        if !info.ram[..info.ram_count as usize].iter().any(|r| r[0] <= kernel.start && kernel.end <= r[1]) {
            panic!("The firmware keeps memory that the kernel needs, {:#x} to {:#x}", kernel.start, kernel.end);
        }
        if !failed(unsafe { (services().exit_boot_services)(image, key) }) {
            return;
        }
    }
    panic!("The firmware does not let go of the machine");
}

/// Send the old interrupt controller's interrupts to the CPU, as a BIOS does.
/// The firmware itself may have used the newer one only.
unsafe fn connect_interrupt_controller() {
    let (low, high): (u32, u32);
    asm!("rdmsr", in("ecx") 0x1B, out("eax") low, out("edx") high);
    if low & 1 << 11 == 0 {
        return; // without a local APIC, there is nothing in between
    }
    let set = |register: u32, value: u32| {
        if low & 1 << 10 != 0 {
            asm!("wrmsr", in("ecx") 0x800 + register / 16, in("eax") value, in("edx") 0);
        } else {
            let base = (high as u64) << 32 | (low & !0xFFF) as u64;
            ((base + register as u64) as *mut u32).write_volatile(value);
        }
    };
    set(0xF0, 0x1FF); // on
    set(0x80, 0); // accept every priority
    set(0x320, 0x10000); // its own timer: off
    set(0x350, 0x700); // first input: the old controller
    set(0x360, 0x400); // second input: non-maskable interrupts
}

// Runs from a page that neither the kernel nor its copy covers.
global_asm!(
    ".global handover, handover_end",
    "handover:",
    "mov cr3, r8",
    "rep movsb",
    "mov edi, {magic}",
    "mov esi, r9d",
    "jmp r10",
    "handover_end:",
    magic = const boot::MAGIC,
);
extern "C" {
    static handover: u8;
    static handover_end: u8;
}

/// Page tables that map the first 4 GiB one to one
fn identity_map(floor: u64) -> u64 {
    let tables = allocate(6 * PAGE, LOADER_DATA, floor);
    let entry = |i: u64| (tables as *mut u64).wrapping_add(i as usize);
    unsafe {
        *entry(0) = tables + PAGE | 3;
        for i in 0..4 {
            *entry(512 + i) = tables + (2 + i) * PAGE | 3;
        }
        for i in 0..2048 {
            *entry(1024 + i) = i << 21 | 0x83; // 2 MiB each
        }
    }
    tables
}

#[no_mangle]
extern "efiapi" fn efi_main(image: Handle, system: *mut SystemTable) -> Status {
    IMAGE.store(image, Relaxed);
    SYSTEM.store(system, Relaxed);
    unsafe { (services().set_watchdog_timer)(0, 0, 0, null()) };
    let _ = writeln!(Console, "Starting Cerne...");

    let cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4) };
    if cr4 & 1 << 12 != 0 {
        panic!("The firmware uses 5-level page tables, which are not supported");
    }

    let device = boot_device(image);
    let root = Node::root(device);
    let kernel = Kernel::load(&root);
    let floor = kernel.end;
    let info_at = allocate(size_of::<Handoff>() as u64, LOADER_DATA, floor);
    let info = unsafe { &mut *(info_at as *mut Handoff) };
    for &b in bytes(root.load(boot::OPTIONS, floor)).trim_ascii() {
        if !info.command_line.push(if b.is_ascii_whitespace() { b' ' } else { b }) {
            panic!("{} is too long", boot::OPTIONS);
        }
    }
    load_programs(&root, info, floor);
    info.partition = partition_id(device);
    if info.command_line.as_str().split(' ').any(|o| o == boot::MEDIUM) {
        let [start, _] = kernel.file;
        // Not where the kernel itself is going to be
        info.kernel_file = if start < floor { root.load(boot::KERNEL, floor).into() } else { kernel.file };
        info.loader_file = root.load(boot::LOADER, floor).into();
    }
    info.rsdp = find_acpi();

    let tables = identity_map(floor);
    let code = allocate(PAGE, LOADER_CODE, floor);
    unsafe {
        let size = (&raw const handover_end).offset_from(&raw const handover) as usize;
        (code as *mut u8).copy_from_nonoverlapping(&raw const handover, size);
    }
    if let Err(why) = choose_screen(info) {
        let _ = writeln!(Console, "Cerne cannot use the screen: {why}.\nStarting without it.");
        unsafe { (services().stall)(5_000_000) };
    }
    exit_boot_services(image, info, &kernel);
    unsafe {
        asm!("cli", "cld");
        connect_interrupt_controller();
        asm!(
            "jmp {code}",
            code = in(reg) code,
            in("rsi") kernel.image, in("rdi") kernel.start, in("rcx") kernel.end - kernel.start,
            in("r8") tables, in("r9") info_at, in("r10") kernel.entry,
            options(noreturn),
        )
    }
}
