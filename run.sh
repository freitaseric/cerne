#!/usr/bin/env bash
# ./run.sh        build and start the desktop in a QEMU window
# ./run.sh shell  build and start a shell on this terminal (Ctrl-A X quits)
# ./run.sh test   build, boot several times in the emulator, check the results
# ./run.sh iso    build a bootable image, build/cerne.iso (needs grub, xorriso)
#
# KEYMAP=us ./run.sh   for a US keyboard; the default is Brazilian ABNT2 (br)
set -euo pipefail
cd "$(dirname "$0")"

# CARGO and CARGO_FLAGS can be overridden for unusual toolchains.
${CARGO:-cargo} build --release ${CARGO_FLAGS:-}
export BIN=target/x86_64-unknown-none/release
# Programs that go into /bin
PROGRAMS="init sh ide ps2 desktop terminal editor files calculator monitor selftest"
KEYMAP=${KEYMAP:-br}
mkdir -p build

new_disk() { # the marker asks the kernel to format it; see kernel/src/fs/cfs.rs
    printf CERNEFMT > "$1"
    truncate -s 16M "$1"
}
modules=$(for p in $PROGRAMS; do printf '%s,' "$BIN/$p"; done)
qemu() { # disk, kernel command line, extra options
    local disk=$1 options=$2; shift 2
    qemu-system-x86_64 -m 256M -cpu max -no-reboot \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 -rtc base=localtime \
        -drive "file=$disk,format=raw,if=ide" \
        -kernel $BIN/kernel -initrd "${modules%,}" -append "exit=qemu keymap=$KEYMAP $options" "$@"
}
run() { # like qemu, with the disk that is kept; status 33 is a regular end
    [ -f build/disk.img ] || new_disk build/disk.img
    local code=0
    qemu build/disk.img "$@" || code=$?
    [ $code = 33 ] || exit $code
}

case "${1:-}" in
"")
    run "" -serial stdio ;;
shell)
    run "init=/bin/sh" -serial mon:stdio -display none ;;
test)
    new_disk build/test.img
    for boot in 1 2; do
        echo "--- boot $boot"
        code=0
        timeout 400 "$0" _boot | tee build/boot$boot.log || code=${PIPESTATUS[0]}
        [ $code = 33 ] || { echo "FAILED (status $code)"; exit 1; }
        grep -aq "boot count on this disk: $boot" build/boot$boot.log || { echo "FAILED: data did not survive"; exit 1; }
    done
    if command -v python3 > /dev/null; then
        echo "--- desktop"
        new_disk build/desktop.img
        "$0" _desktop
    else
        echo "python3 not found: skipping the desktop test"
    fi
    echo "all boots passed" ;;
_boot)
    qemu build/test.img "init=/bin/selftest selftest" -serial stdio -display none < /dev/null ;;
_desktop)
    KEYMAP=br; python3 tests/desktop.py ;;
_qemu) # for tests/desktop.py
    shift; qemu "$@" ;;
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
    grub-mkrescue -o build/cerne.iso build/iso ;;
*)
    sed -n '2,7p' "$0"; exit 2 ;;
esac
