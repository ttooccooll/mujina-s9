#!/bin/sh
# Run mujina-minerd on an S9 for a while, from RAM, then hand the
# machine back to the stock miner.
#
# Run on the miner, after copying the binary to /tmp/mujina-minerd:
#   ssh root@MINER 'MINUTES=10 sh -s' < scripts/s9/trial.sh
#
# Pool settings come from MUJINA_POOL_URL, MUJINA_POOL_USER and
# MUJINA_POOL_PASS. Without them the trial mines to the first pool in
# /etc/bosminer.toml, if it is a Stratum V1 pool, so the comparison with
# the stock miner is on the same pool. Every MUJINA_S9_* setting is
# passed through.
#
# Nothing is written to flash: the binary and the log stay in /tmp,
# which this script checks is RAM. The stock miner is stopped with its
# own init script and started again the same way when the run ends,
# however it ends. A reboot also brings the stock miner back.
#
# What this script prints has the pool login hidden. The log itself does
# not: mask the user in it before sharing it.

set -u
BIN=${BIN:-/tmp/mujina-minerd}
LOG=${LOG:-/tmp/mujina.log}
MINUTES=${MINUTES:-10}

die() { echo "trial: $*" >&2; exit 1; }

# Copies stdin to stdout with the pool login hidden: the value after
# "user=" or "user:" up to the next comma, a login inside a pool URL if
# it has no comma, slash or space, the login in the Stratum messages
# that MUJINA_LOG=trace writes, and any bech32 address left over. Basic
# regular expressions only, for busybox.
mask_login() {
    sed -e 's/\(user[a-z]*"*[[:space:]]*[=:][[:space:]]*\)"[^"]*"/\1<hidden>/g' \
        -e 's/\(user[a-z]*"*[[:space:]]*[=:][[:space:]]*\)[^,]*/\1<hidden>/g' \
        -e 's#://[^/,[:space:]]*@#://<hidden>@#g' \
        -e 's/\("mining\.authorize","params":\[\).*/\1"<hidden>"]}/' \
        -e 's/\("mining\.submit","params":\[\)"[^"]*"/\1"<hidden>"/' \
        -e 's/bc1[pq][0-9a-z]\{20,\}/<hidden>/g'
}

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

# The first value of key $1 in the first [[group.pool]] of bosminer.toml.
pool_value() {
    awk -v key="$1" -v q="'" '
        /^\[\[group\.pool\]\]/ { inpool = 1; next }
        /^\[/ { if (inpool) exit }
        inpool && $1 == key {
            sub(/^[^=]*=[ \t]*/, "")
            gsub("^[\"" q "]|[\"" q "][ \t]*$", "")
            print; exit
        }' /etc/bosminer.toml 2>/dev/null
}
if [ -z "${MUJINA_POOL_URL:-}" ]; then
    url=$(pool_value url)
    case "$url" in
        stratum+tcp://*|stratum://*)
            export MUJINA_POOL_URL="$url"
            export MUJINA_POOL_USER="$(pool_value user)"
            pass=$(pool_value password)
            [ -n "$pass" ] && export MUJINA_POOL_PASS="$pass"
            echo "trial: mining to the stock miner's pool $url" | mask_login
            ;;
        "") echo "trial: no pool given and none in bosminer.toml; mining to the dummy source" ;;
        *) echo "trial: stock pool $url is not Stratum V1; set MUJINA_POOL_URL" | mask_login ;;
    esac
fi

pid=""
# Stops mujina-minerd if it runs. SIGINT lets it switch the hashboards
# off before it exits.
stop_mujina() {
    [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null || return 0
    kill -INT "$pid"
    i=0
    while kill -0 "$pid" 2>/dev/null && [ $i -lt 30 ]; do sleep 1; i=$((i + 1)); done
    kill -KILL "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
}
# Never start the stock miner while mujina-minerd still drives the
# boards, however the script ends.
restore() {
    stop_mujina
    echo "trial: starting $stock again"
    /etc/init.d/$stock start
}
trap restore EXIT
trap 'exit 1' INT TERM HUP

echo "trial: stopping $stock"
/etc/init.d/$stock stop
sleep 3
# Match the daemon itself, not bosminer_report or bosminer_monitor,
# which Braiins OS keeps running after `bosminer stop`.
if ps | grep -v grep | grep -qE "(^|[ /])$stock( |\$)"; then
    die "$stock is still running"
fi

echo "trial: running $BIN for $MINUTES minutes, log in $LOG"
MUJINA_S9=1 MUJINA_USB_DISABLE=1 MUJINA_LOG=${MUJINA_LOG:-info} \
    "$BIN" >"$LOG" 2>&1 &
pid=$!

end=$(( $(date +%s) + MINUTES * 60 ))
while kill -0 "$pid" 2>/dev/null && [ "$(date +%s)" -lt "$end" ]; do
    sleep 10
    [ "${QUIET:-0}" = 1 ] || tail -n 2 "$LOG" | mask_login
done

if kill -0 "$pid" 2>/dev/null; then
    echo "trial: time is up, stopping mujina-minerd"
    stop_mujina
else
    echo "trial: mujina-minerd exited early"
    wait "$pid" 2>/dev/null
fi
echo "trial: last lines of the log"
tail -n 40 "$LOG" | mask_login
