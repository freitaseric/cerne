#!/usr/bin/env bash
# ./run.sh        build and start with a shell on this terminal (Ctrl-A X quits)
# ./run.sh test   build, boot twice in the emulator, and check the results
# ./run.sh iso    build a bootable image, build/cerne.iso (needs grub, xorriso)
set -euo pipefail
cd "$(dirname "$0")"

# CARGO and CARGO_FLAGS can be overridden for unusual toolchains.
${CARGO:-cargo} build --release ${CARGO_FLAGS:-}
bin=target/x86_64-unknown-none/release
mkdir -p build

new_disk() { # the marker asks the kernel to format it; see kernel/src/fs/cfs.rs
    printf CERNEFMT > "$1"
    truncate -s 16M "$1"
}
qemu() { # disk, kernel command line, extra options
    local disk=$1 options=$2; shift 2
    qemu-system-x86_64 -m 128M -cpu max -display none -no-reboot \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -drive "file=$disk,format=raw,if=ide" \
        -kernel $bin/kernel -initrd "$bin/sh,$bin/ide,$bin/selftest" -append "exit=qemu $options" "$@"
}

case "${1:-}" in
"")
    [ -f build/disk.img ] || new_disk build/disk.img
    code=0
    qemu build/disk.img "" -serial mon:stdio || code=$?
    [ $code = 33 ] || exit $code ;;
test)
    rm -f build/test.img
    new_disk build/test.img
    for boot in 1 2; do
        echo "--- boot $boot"
        code=0
        timeout 400 "$0" _boot | tee build/boot$boot.log || code=${PIPESTATUS[0]}
        [ $code = 33 ] || { echo "FAILED (status $code)"; exit 1; }
        grep -q "boot count on this disk: $boot" build/boot$boot.log || { echo "FAILED: data did not survive"; exit 1; }
    done
    echo "both boots passed" ;;
_boot)
    qemu build/test.img "init=/bin/selftest selftest" -serial stdio < /dev/null ;;
iso)
    rm -rf build/iso
    mkdir -p build/iso/boot/grub
    cp $bin/kernel $bin/sh $bin/ide $bin/selftest build/iso/boot/
    cat > build/iso/boot/grub/grub.cfg <<'CFG'
set timeout=2
menuentry "Cerne" {
    multiboot /boot/kernel
    module /boot/sh sh
    module /boot/ide ide
    module /boot/selftest selftest
}
CFG
    grub-mkrescue -o build/cerne.iso build/iso ;;
*)
    sed -n '2,4p' "$0"; exit 2 ;;
esac
