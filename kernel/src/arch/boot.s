# Two ways in: from a Multiboot 1 loader (32-bit protected mode, paging off) and
# from our own UEFI loader (64-bit mode, see boot/src/lib.rs). Both load the
# page tables below and jump to the higher half.
.set KBASE, 0xFFFFFFFF80000000
.set MB_FLAGS, 0x00010007          # page-aligned modules, memory map, video mode, load addresses

.section .multiboot, "a"
.balign 4
mb_header:
    .long 0x1BADB002
    .long MB_FLAGS
    .long -(0x1BADB002 + MB_FLAGS)
    .long mb_header                # header_addr
    .long mb_header                # load_addr
    .long __load_end_phys
    .long __bss_end_phys
    .long start_multiboot
    .long 0, 1024, 768, 32         # preferred screen: linear, width, height, depth

.section .boot.text, "ax"
.code32
start_multiboot:
    cli
    cld
    mov edi, eax                   # multiboot magic
    mov esi, ebx                   # multiboot info (physical)

    mov eax, offset boot_pml4 - KBASE
    mov cr3, eax
    mov eax, 1 << 5                # PAE
    mov cr4, eax
    mov ecx, 0xC0000080
    rdmsr
    or eax, 1 << 8                 # long mode
    wrmsr
    mov eax, 0x80000011            # PG ET PE
    mov cr0, eax

    lgdt [boot_gdtr]
    mov esp, offset boot_stack_top - KBASE
    push 0x08
    mov eax, offset boot64
    push eax
    retf

.code64
# The ELF entry point. edi: boot::MAGIC, esi: Handoff (physical)
.global start_uefi
start_uefi:
    mov eax, offset boot_pml4 - KBASE
    mov cr3, rax
boot64:
    # Everything that the firmware may have set up differently
    mov eax, (1 << 5) | (1 << 9) | (1 << 10)  # PAE, OSFXSR, OSXMMEXCPT
    mov cr4, rax
    mov ecx, 0xC0000080
    rdmsr
    or eax, 1 << 11                           # no-execute
    wrmsr
    mov eax, 0x80010033                       # PG WP NE ET MP PE; EM and TS clear
    mov cr0, rax

    xor eax, eax
    mov ss, ax
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    movabs rsp, offset boot_stack_top
    xor ebp, ebp
    movabs rax, offset kernel_main
    call rax
    ud2

.section .boot.data, "a"
.balign 8
boot_gdt:
    .quad 0
    .quad 0x00AF9A000000FFFF
boot_gdtr:
    .word 15
    .long boot_gdt

.section .data
.balign 4096
.global boot_pdpt_phys
.global boot_pds
# Direct map at entry 256 and, for now, identity map at 0; kernel window at 511
boot_pml4:
    .quad boot_pdpt_phys - KBASE + 3
    .skip 255 * 8
    .quad boot_pdpt_phys - KBASE + 3
    .skip 254 * 8
    .quad boot_pdpt_kernel - KBASE + 3
boot_pdpt_phys:
    .quad boot_pds - KBASE + 0x0003, boot_pds - KBASE + 0x1003
    .quad boot_pds - KBASE + 0x2003, boot_pds - KBASE + 0x3003
    .skip 508 * 8
# The window at -2 GiB: first 1 GiB
boot_pdpt_kernel:
    .skip 510 * 8
    .quad boot_pds - KBASE + 3, 0
# 2048 large pages = first 4 GiB of physical memory
boot_pds:
    .set page, 0
    .rept 2048
    .quad page + 0x83              # present | writable | 2 MiB
    .set page, page + 0x200000
    .endr

.section .bss
.balign 4096
boot_stack:       .skip 65536
boot_stack_top:
