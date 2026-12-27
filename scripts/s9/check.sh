#!/bin/sh
# Look at an S9 running Braiins OS without changing anything on it.
#
# Run on the miner: ssh root@MINER 'sh -s' < scripts/s9/check.sh
#
# It prints what mujina-minerd needs from the control board (the FPGA
# blocks, the I2C bus, the GPIO lines, room in RAM) and what the stock
# miner is doing now, so a later run has something to compare against.
# It only reads files and asks the stock miner's API for its numbers.

section() { printf '\n== %s\n' "$1"; }

section "System"
uname -a
cat /etc/os-release 2>/dev/null | grep -E '^(NAME|VERSION|PRETTY_NAME)='
for f in /etc/bos_version /etc/bos_mode /etc/bos_platform; do
    [ -r "$f" ] && printf '%s: %s\n' "$f" "$(cat "$f")"
done
grep -m1 -E 'model name|Processor' /proc/cpuinfo
grep -E '^(MemTotal|MemAvailable)' /proc/meminfo
uptime

section "Where a test build can live"
# A test build goes in /tmp. It must be RAM, so nothing is written to
# the miner's flash.
mount | grep -E ' /tmp ' || echo "/tmp is not its own mount"
df -k /tmp | tail -1

section "FPGA blocks (UIO)"
found=0
for d in /sys/class/uio/uio*; do
    [ -d "$d" ] || continue
    found=1
    size=$(cat "$d/maps/map0/size" 2>/dev/null)
    printf '%-8s %-16s %s\n' "$(basename "$d")" "$(cat "$d/name")" "$size"
done
[ "$found" = 1 ] || echo "no UIO devices"

section "I2C buses"
ls /dev/i2c-* 2>/dev/null || echo "no i2c-dev nodes"

section "GPIO"
for c in /sys/class/gpio/gpiochip*; do
    [ -d "$c" ] || continue
    printf '%s label=%s base=%s ngpio=%s\n' "$(basename "$c")" \
        "$(cat "$c/label")" "$(cat "$c/base")" "$(cat "$c/ngpio")"
done
# Plug lines are 897..904 for connectors 1..8 and reset lines 888..895.
# They are only read here if the stock miner has already exported them.
for chain in 6 7 8; do
    plug=$((897 + chain - 1))
    reset=$((888 + chain - 1))
    p=$(cat /sys/class/gpio/gpio$plug/value 2>/dev/null || echo "?")
    r=$(cat /sys/class/gpio/gpio$reset/value 2>/dev/null || echo "?")
    printf 'chain %s: plugged=%s reset_line=%s\n' "$chain" "$p" "$r"
done

section "Stock miner"
ps | grep -E 'bosminer|bmminer|cgminer' | grep -v grep
ls /etc/init.d/ 2>/dev/null | grep -E 'bosminer|bmminer|cgminer|miner'

# Some busybox builds of nc have no -w. The API closes the connection
# after its reply, so plain nc ends by itself there.
if nc -h 2>&1 | grep -q -- '-w'; then
    nc_api() { nc -w 3 127.0.0.1 4028; }
else
    nc_api() { nc 127.0.0.1 4028; }
fi
api() {
    printf '{"command":"%s"}' "$1" | nc_api 2>/dev/null | tr -d '\000'
    echo
}
for cmd in summary devs temps fans tunerstatus; do
    printf -- '-- %s\n' "$cmd"
    api "$cmd"
done

section "Pool"
# The URL, and that a user is set. The user's value is hidden, as is any
# login inside the URL, and the password is never read, so that the
# output can be shared.
mask_pool() {
    sed -e 's/^\([[:space:]]*user[[:space:]]*=[[:space:]]*\).*/\1<hidden>/' \
        -e 's#://.*@#://<hidden>@#'
}
if pool=$(grep -E '^[[:space:]]*(url|user)[[:space:]]*=' /etc/bosminer.toml 2>/dev/null); then
    printf '%s\n' "$pool" | mask_pool
else
    echo "no /etc/bosminer.toml"
fi
