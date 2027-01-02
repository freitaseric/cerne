#!/usr/bin/env bash
# ./run.sh        build and start the desktop in a QEMU window
# ./run.sh shell  build and start a shell on this terminal (Ctrl-A X quits)
# ./run.sh test   build, boot several times in the emulator, check the results
# ./run.sh test <name>   only tests/features/<name>.py
# ./run.sh uefi   like a real PC: started by UEFI firmware, from a disk image
#                 (build/disk-boot.img). OVMF=<file> if the firmware is not found
# ./run.sh image  build the installation medium, build/cerne.img: for a USB stick,
#                 or as a disk of a virtual machine with UEFI
# ./run.sh iso    build a bootable image, build/cerne.iso (needs grub, xorriso).
#                 On macOS, set GRUB_MKRESCUE to a grub-mkrescue for i386-pc
# ./run.sh cd <file.iso>   start the desktop with this disc in the CD drive
#
# KEYMAP=us ./run.sh   for a US keyboard; the default is Brazilian ABNT2 (br)
set -euo pipefail
cd "$(dirname "$0")"

# CARGO and CARGO_FLAGS can be overridden for unusual toolchains.
[ -n "${BUILT:-}" ] || ${CARGO:-cargo} build --release ${CARGO_FLAGS:-}
export PYTHONUNBUFFERED=1 BIN=target/x86_64-unknown-none/release
# Programs that go into /bin: everything in user/src/bin and system
PROGRAMS=$(for p in user/src/bin/* system/*; do basename "$p" .rs; done)
KEYMAP=${KEYMAP:-br}
mkdir -p build

new_disk() { # the marker asks the kernel to format it; see cfs/src/lib.rs
    dd if=/dev/zero of="$1" bs=1048576 count=16 2> /dev/null
    printf CERNEFMT | dd of="$1" conv=notrunc 2> /dev/null
}
limit() { # seconds, command. macOS has no `timeout`; there, do without
    if command -v timeout > /dev/null; then timeout "$@"; else shift; "$@"; fi
}
host() { ${RUSTC:-rustc} -vV | sed -n 's/^host: //p'; }
modules=$(for p in $PROGRAMS; do printf '%s,' "$BIN/$p"; done)
# DRIVE=if=none,id=disk leaves it to a -device. Restarting ends QEMU, unless
# REBOOT=reset. Turning off does so with status 33 or, if EXIT is empty, as on a PC.
machine() { # disk, options for QEMU
    local disk=$1; shift
    ${EXEC:-} qemu-system-x86_64 -m 256M -cpu max -action "reboot=${REBOOT:-shutdown}" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 -rtc base=localtime \
        -drive "file=$disk,format=raw,${DRIVE:-if=ide}" "$@"
}
qemu() { # disk, kernel command line, extra options
    local disk=$1 options=$2; shift 2
    machine "$disk" -kernel $BIN/kernel -initrd "${modules%,}" -append "${EXIT-exit=qemu} keymap=$KEYMAP $options" "$@"
}
image() { # output, kernel command line: a disk that UEFI starts the system from
    ${CARGO:-cargo} build -q --release -p boot --bin bootx64 --target x86_64-unknown-uefi
    ${CARGO:-cargo} run -q --release -p image --target "$(host)" -- "$1" \
        target/x86_64-unknown-uefi/release/bootx64.efi $BIN/kernel "$2" \
        $(for p in $PROGRAMS; do echo "$BIN/$p"; done)
}
firmware() { # disk, extra options: UEFI firmware starts what it finds on the disks
    local disk=$1 firmware=${OVMF:-} f; shift
    for f in "$(dirname "$(command -v qemu-system-x86_64)")/../share/qemu/edk2-x86_64-code.fd" \
        /usr/share/OVMF/OVMF_CODE{_4M,}.fd /usr/share/edk2/ovmf/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE{.4m,}.fd; do
        [ -n "$firmware" ] || [ ! -f "$f" ] || firmware=$f
    done
    [ -n "$firmware" ] || { echo "No UEFI firmware for QEMU found (OVMF). Set OVMF=<file>."; exit 2; }
    machine "$disk" -drive "if=pflash,format=raw,readonly=on,file=$firmware" "$@"
}
uefi() { # like qemu, but the firmware starts our loader from a disk of its own
    local disk=$1 options=$2 image=${1%.img}-boot.img; shift 2
    image "$image" "${EXIT-exit=qemu} keymap=$KEYMAP $options"
    firmware "$disk" -drive "file=$image,format=raw,if=virtio,readonly=on" "$@"
}
run() { # qemu or uefi with the disk that is kept; status 33 is a regular end
    local start=$1; shift
    [ -f build/disk.img ] || new_disk build/disk.img
    local code=0
    REBOOT=reset $start build/disk.img "$@" || code=$?
    [ $code = 33 ] || exit $code
}

case "${1:-}" in
"")
    run qemu "" -serial stdio ;;
uefi)
    run uefi "" -serial stdio ;;
cd)
    [ -f "${2:-}" ] || { echo "usage: ./run.sh cd <file.iso>"; exit 2; }
    run qemu "" -serial stdio -cdrom "$2" ;;
shell)
    run qemu "init=/bin/sh" -serial mon:stdio -display none ;;
test)
    if [ -n "${2:-}" ]; then
        KEYMAP=br exec python3 "tests/features/$2.py"
    fi
    echo "--- library tests, on this computer"
    ${CARGO:-cargo} test -q --lib --bins --tests -p acpi -p canvas -p cfs -p esp -p font -p netstack -p package -p picture -p seiva -p setup -p tarefas -p vitrine --target "$(host)"
    # The programs of drivers do not build here, only their libraries.
    ${CARGO:-cargo} test -q --lib -p usb -p audio --target "$(host)"
    jobs="_boots"
    if command -v python3 > /dev/null; then
        # The tests package them, each with a key of its own.
        ${CARGO:-cargo} build -q --release -p tarefas -p vitrine ${CARGO_FLAGS:-}
        jobs="$jobs _desktop _install $(cd tests/features && ls *.py 2> /dev/null | sed 's/\.py$//' || true)"
    else
        echo "python3 not found: skipping the desktop tests"
    fi
    # Each has its own disk, so they can run side by side. More than a few at
    # a time slow each other down until time limits are missed.
    echo "$jobs" | tr ' ' '\n' | BUILT=1 xargs -P "${JOBS:-4}" -I {} "$0" _job {}
    echo "all boots passed" ;;
_job) # one part of the tests; its output goes to a file, and to the screen if it fails
    log=build/test-$2.log
    case "$2" in _*) set -- "$2" ;; *) set -- test "$2" ;; esac
    if "$0" "$@" > "$log" 2>&1; then
        echo "ok      ${*: -1}"
    else
        echo "FAILED  ${*: -1}; see $log"; tail -40 "$log"; exit 1
    fi ;;
_boots)
    new_disk build/test.img
    for boot in 1 2; do
        echo "--- boot $boot"
        code=0
        limit 400 "$0" _boot | tee build/boot$boot.log || code=${PIPESTATUS[0]}
        [ $code = 33 ] || { echo "FAILED (status $code)"; exit 1; }
        grep -aq "boot count on this disk: $boot" build/boot$boot.log || { echo "FAILED: data did not survive"; exit 1; }
    done ;;
_boot)
    qemu build/test.img "init=/bin/selftest selftest" -serial stdio -display none < /dev/null ;;
_desktop)
    new_disk build/desktop.img
    KEYMAP=br; python3 tests/desktop.py ;;
_install)
    KEYMAP=br; python3 tests/install.py ;;
_image) # output, options
    image "$2" "exit=qemu keymap=$KEYMAP $3" ;;
_firmware) # disk, options for QEMU
    shift; EXEC=exec; firmware "$@" ;;
_qemu | _uefi) # for tests/qemu.py
    start=${1#_}; shift; EXEC=exec; $start "$@" ;;
image)
    image build/cerne.img "medium keymap=$KEYMAP" ;;
iso)
    rm -rf build/iso
    mkdir -p build/iso/boot/grub
    cp $BIN/kernel build/iso/boot/
    {
        echo 'set timeout=2'
        echo 'insmod all_video'
        echo 'menuentry "Cerne" {'
        echo "    multiboot /boot/kernel keymap=$KEYMAP"
        for p in $PROGRAMS; do
            cp "$BIN/$p" build/iso/boot/
            echo "    module /boot/$p $p"
        done
        echo '}'
    } > build/iso/boot/grub/grub.cfg
    ${GRUB_MKRESCUE:-grub-mkrescue} -o build/cerne.iso build/iso ;;
*)
    sed -n '2,16p' "$0"; exit 2 ;;
esac
