#!/bin/sh
# Run mujina-minerd on an S9 for a while, from RAM, then hand the
# machine back to the stock miner.
#
# Run on the miner, after copying the binary to /tmp/mujina-minerd:
#   ssh root@MINER 'MINUTES=10 sh -s' < scripts/s9/trial.sh
#
# Pool settings come from MUJINA_POOL_URL, MUJINA_POOL_USER and
# MUJINA_POOL_PASS, and every MUJINA_S9_* setting is passed through.
#
# Nothing is written to flash: the binary and the log stay in /tmp,
# which this script checks is RAM. The stock miner is stopped with its
# own init script and started again the same way when the run ends,
# however it ends. A reboot also brings the stock miner back.

set -u
BIN=${BIN:-/tmp/mujina-minerd}
LOG=${LOG:-/tmp/mujina.log}
MINUTES=${MINUTES:-10}

die() { echo "trial: $*" >&2; exit 1; }

[ -x "$BIN" ] || die "$BIN is missing or not executable"
fs=$(awk '$2 == "/tmp" { print $3 }' /proc/mounts)
case "$fs" in
    tmpfs|ramfs) ;;
    *) die "/tmp is '$fs', not RAM; refusing to run" ;;
esac

stock=""
for s in bosminer bmminer cgminer; do
    if [ -x "/etc/init.d/$s" ]; then stock=$s; break; fi
done
[ -n "$stock" ] || die "no stock miner init script found"

restore() {
    echo "trial: starting $stock again"
    /etc/init.d/$stock start
}
trap restore EXIT
trap 'exit 1' INT TERM HUP

echo "trial: stopping $stock"
/etc/init.d/$stock stop
sleep 3
if ps | grep -v grep | grep -q "$stock"; then
    die "$stock is still running"
fi

echo "trial: running $BIN for $MINUTES minutes, log in $LOG"
MUJINA_S9=1 MUJINA_USB_DISABLE=1 MUJINA_LOG=${MUJINA_LOG:-info} \
    "$BIN" >"$LOG" 2>&1 &
pid=$!

end=$(( $(date +%s) + MINUTES * 60 ))
while kill -0 "$pid" 2>/dev/null && [ "$(date +%s)" -lt "$end" ]; do
    sleep 10
    tail -n 2 "$LOG"
done

if kill -0 "$pid" 2>/dev/null; then
    echo "trial: time is up, stopping mujina-minerd"
    kill -INT "$pid"
    # The daemon switches the hashboards off before it exits.
    i=0
    while kill -0 "$pid" 2>/dev/null && [ $i -lt 30 ]; do sleep 1; i=$((i + 1)); done
    kill -KILL "$pid" 2>/dev/null
else
    echo "trial: mujina-minerd exited early"
fi
wait "$pid" 2>/dev/null
echo "trial: last lines of the log"
tail -n 40 "$LOG"
