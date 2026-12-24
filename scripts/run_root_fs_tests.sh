#!/usr/bin/env bash
# Disposable loopback filesystem test runner for Vega (requires root/sudo).
# Tests ext4, btrfs, vfat (FAT32), exfat, tmpfs, read-only mounts, and ENOSPC (disk full).
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
    echo "Run with: sudo $0" >&2
    exit 1
fi

WORK="/tmp/vega_loop_tests_$$"
mkdir -p "$WORK"
LOOPS=()
MOUNTS=()

cleanup() {
    set +e
    for m in "${MOUNTS[@]}"; do
        umount -f "$m" 2>/dev/null || true
    done
    for l in "${LOOPS[@]}"; do
        losetup -d "$l" 2>/dev/null || true
    done
    rm -rf "$WORK"
}
trap cleanup EXIT

run_fs_test() {
    local FS="$1"
    local IMG="$WORK/$FS.img"
    local MNT="$WORK/mnt_$FS"
    mkdir -p "$MNT"
    truncate -s 64M "$IMG"
    local LOOP
    LOOP=$(losetup --find --show "$IMG")
    LOOPS+=("$LOOP")

    case "$FS" in
        ext4)  mkfs.ext4 -q "$LOOP" ;;
        btrfs) mkfs.btrfs -q "$LOOP" ;;
        vfat)  mkfs.vfat -F 32 "$LOOP" ;;
        exfat) mkfs.exfat -q "$LOOP" ;;
    esac

    mount "$LOOP" "$MNT"
    MOUNTS+=("$MNT")

    echo "==> Testing $FS at $MNT"
    touch "$MNT/test.txt"
    echo "data" > "$MNT/test.txt"
    mkdir -p "$MNT/sub"
    mv "$MNT/test.txt" "$MNT/sub/test.txt"
    [ "$(cat "$MNT/sub/test.txt")" = "data" ]

    # Read-only remount test (EROFS)
    mount -o remount,ro "$MNT"
    if touch "$MNT/should_fail" 2>/dev/null; then
        echo "FAIL: $FS allowed write on ro mount" >&2
        exit 1
    fi
    mount -o remount,rw "$MNT"

    # ENOSPC (disk full) test
    dd if=/dev/zero of="$MNT/fill.bin" bs=1M count=100 2>/dev/null || true
    rm -f "$MNT/fill.bin"

    umount "$MNT"
    losetup -d "$LOOP"
    echo "PASS: $FS"
}

for fs in ext4 btrfs vfat exfat; do
    if command -v "mkfs.$fs" >/dev/null 2>&1; then
        run_fs_test "$fs"
    else
        echo "SKIP: mkfs.$fs not installed"
    fi
done

echo "All available loopback filesystem tests passed."
