# Multiboot 1 entry: 32-bit protected mode, paging off. Build temporary page
# tables, switch to long mode, jump to the higher half.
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
    .long _start
    .long 0, 1024, 768, 32         # preferred screen: linear, width, height, depth

.section .boot.text, "ax"
.code32
.global _start
_start:
    cli
    cld
    mov esi, eax                   # multiboot magic
    mov ebp, ebx                   # multiboot info (physical)
    mov esp, offset boot_stack_top - KBASE

    # 2048 large pages = first 4 GiB of physical memory
    mov edi, offset boot_pds - KBASE
    mov eax, 0x83                  # present | writable | 2 MiB
    mov ecx, 2048
1:  mov [edi], eax
    mov dword ptr [edi + 4], 0
    add edi, 8
    add eax, 0x200000
    loop 1b

    # Direct map (and, for now, identity map): PDPT entries 0..4
    mov edi, offset boot_pdpt_phys - KBASE
    mov eax, offset boot_pds - KBASE + 3
    mov ecx, 4
2:  mov [edi], eax
    add edi, 8
    add eax, 0x1000
    loop 2b

    # Kernel window at -2 GiB: first 1 GiB
    mov edi, offset boot_pdpt_kernel - KBASE
    mov eax, offset boot_pds - KBASE + 3
    mov [edi + 510 * 8], eax

    mov edi, offset boot_pml4 - KBASE
    mov eax, offset boot_pdpt_phys - KBASE + 3
    mov [edi], eax
    mov [edi + 256 * 8], eax
    mov eax, offset boot_pdpt_kernel - KBASE + 3
    mov [edi + 511 * 8], eax
    mov cr3, edi

    mov eax, cr4
    or eax, (1 << 5) | (1 << 9) | (1 << 10)   # PAE, OSFXSR, OSXMMEXCPT
    mov cr4, eax
    mov ecx, 0xC0000080
    rdmsr
    or eax, (1 << 8) | (1 << 11)              # long mode, no-execute
    wrmsr
    mov eax, 0x80010033                       # PG WP NE ET MP PE; EM and TS clear
    mov cr0, eax

    lgdt [boot_gdtr]
    mov eax, offset boot64
    push 0x08
    push eax
    retf

.code64
boot64:
    xor eax, eax
    mov ss, ax
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    movabs rsp, offset boot_stack_top
    mov edi, esi
    mov esi, ebp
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

.section .bss
.balign 4096
.global boot_pdpt_phys
.global boot_pds
boot_pml4:        .skip 4096
boot_pdpt_phys:   .skip 4096
boot_pdpt_kernel: .skip 4096
boot_pds:         .skip 4 * 4096
boot_stack:       .skip 65536
boot_stack_top:
