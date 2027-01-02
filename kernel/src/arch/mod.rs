//! Everything specific to x86_64. The rest of the kernel only uses the
//! functions exported here.
pub mod interrupts;
pub mod segments;

use core::arch::{asm, global_asm};

global_asm!(include_str!("boot.s"));
global_asm!(include_str!("entry.s"));

pub unsafe fn outb(port: u16, v: u8) {
    asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags));
}
pub unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags));
    v
}
pub unsafe fn outw(port: u16, v: u16) {
    asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags));
}
pub unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    asm!("in ax, dx", in("dx") port, out("ax") v, options(nomem, nostack, preserves_flags));
    v
}
pub unsafe fn outl(port: u16, v: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") v, options(nomem, nostack, preserves_flags));
}
pub unsafe fn inl(port: u16) -> u32 {
    let v: u32;
    asm!("in eax, dx", in("dx") port, out("eax") v, options(nomem, nostack, preserves_flags));
    v
}

pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq; pop {}", out(reg) flags, options(preserves_flags)) };
    flags & (1 << 9) != 0
}
// No `nomem` on these two: they must also act as compiler barriers.
pub fn disable_interrupts() {
    unsafe { asm!("cli", options(nostack)) }
}
pub fn enable_interrupts() {
    unsafe { asm!("sti", options(nostack)) }
}
/// Enable interrupts and sleep until one arrives. `sti` takes effect only after
/// the next instruction, so a wakeup cannot slip in between.
pub fn wait_for_interrupt() {
    unsafe { asm!("sti; hlt", options(nostack)) }
}
pub fn halt_forever() -> ! {
    loop {
        unsafe { asm!("cli; hlt", options(nostack)) }
    }
}

/// The last way to restart: without a table of handlers, any exception makes the
/// CPU give up, and the PC starts again.
pub fn reset_by_fault() -> ! {
    let none = [0u16; 5];
    unsafe { asm!("lidt [{}]", "int3", "ud2", in(reg) &none, options(noreturn)) }
}

pub fn load_page_table(phys: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) phys, options(nostack, preserves_flags)) }
}
pub fn flush_page(va: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags)) }
}
pub fn fault_address() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}
pub fn cycles() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

pub unsafe fn read_msr(register: u32) -> u64 {
    let (low, high): (u32, u32);
    asm!("rdmsr", in("ecx") register, out("eax") low, out("edx") high, options(nostack, preserves_flags));
    (high as u64) << 32 | low as u64
}
pub unsafe fn write_msr(register: u32, v: u64) {
    asm!("wrmsr", in("ecx") register, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack, preserves_flags));
}

/// Make page-table attribute 4 mean "write-combining", which makes drawing to
/// the screen fast. By default it repeats attribute 0.
pub fn enable_write_combining() {
    const PAT: u32 = 0x277;
    unsafe { write_msr(PAT, read_msr(PAT) & !(0xFF << 32) | 1 << 32) };
}

/// Stop the kernel from executing (SMEP) or touching (SMAP) user pages by
/// accident. User memory is reached through the direct map instead, so SMAP
/// never has to be lifted.
pub fn enable_user_page_protection() -> (bool, bool) {
    let max = core::arch::x86_64::__cpuid(0).eax;
    let ebx = if max >= 7 { core::arch::x86_64::__cpuid_count(7, 0).ebx } else { 0 };
    let (smep, smap) = (ebx & (1 << 7) != 0, ebx & (1 << 20) != 0);
    unsafe {
        let mut cr4: u64;
        asm!("mov {}, cr4", out(reg) cr4);
        cr4 |= (smep as u64) << 20 | (smap as u64) << 21;
        asm!("mov cr4, {}", in(reg) cr4);
    }
    (smep, smap)
}

/// x87/SSE registers of a user process. The kernel itself is compiled
/// soft-float, so these only need saving on a context switch.
#[repr(C, align(16))]
pub struct FpuState([u8; 512]);

impl FpuState {
    pub fn new() -> Self {
        let mut s = [0; 512];
        s[0..2].copy_from_slice(&0x037Fu16.to_le_bytes()); // x87 control word
        s[24..28].copy_from_slice(&0x1F80u32.to_le_bytes()); // MXCSR: all masked
        Self(s)
    }
    pub unsafe fn save(this: *mut Self) {
        asm!("fxsave64 [{}]", in(reg) this, options(nostack, preserves_flags));
    }
    pub unsafe fn restore(this: *const Self) {
        asm!("fxrstor64 [{}]", in(reg) this, options(nostack, preserves_flags));
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl TrapFrame {
    /// The state a fresh user program starts in.
    pub fn user(rip: u64, rsp: u64, args: (u64, u64)) -> Self {
        Self {
            rip,
            rsp,
            rdi: args.0,
            rsi: args.1,
            cs: segments::USER_CODE,
            ss: segments::USER_DATA,
            rflags: 0x202, // interrupts on, I/O privilege 0
            ..Self::default()
        }
    }
    pub fn from_user(&self) -> bool {
        self.cs & 3 == 3
    }
}

extern "C" {
    pub fn enter_user(frame: *const TrapFrame) -> !;
    pub fn switch_context(save_rsp: *mut u64, load_rsp: u64);
    pub fn task_trampoline();
}
