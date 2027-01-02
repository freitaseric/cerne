ENTRY(start_uefi)
KERNEL_BASE = 0xFFFFFFFF80000000;

/* Loaded at 1 MiB physical. Only .boot runs at its physical address; the rest
   is linked in the top 2 GiB so user space owns the whole lower half. */
SECTIONS
{
    . = 1M;
    .boot : { KEEP(*(.multiboot)) *(.boot.text) *(.boot.data) }

    . = ALIGN(4K) + KERNEL_BASE;
    __text_start = .;
    .text : AT(ADDR(.text) - KERNEL_BASE) { *(.text .text.*) }

    . = ALIGN(4K);
    __rodata_start = .;
    .rodata : AT(ADDR(.rodata) - KERNEL_BASE) { *(.rodata .rodata.*) }

    . = ALIGN(4K);
    __data_start = .;
    .data : AT(ADDR(.data) - KERNEL_BASE) { *(.data .data.*) *(.got .got.*) }
    __load_end_phys = . - KERNEL_BASE;

    .bss ALIGN(4K) : AT(ADDR(.bss) - KERNEL_BASE) { *(.bss .bss.*) *(COMMON) }
    . = ALIGN(4K);
    __kernel_end = .;
    __bss_end_phys = . - KERNEL_BASE;

    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment*) }
}
