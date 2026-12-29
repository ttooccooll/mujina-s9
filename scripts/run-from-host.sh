#!/bin/sh
# From a computer on the same network: check an S9, copy the build to
# its RAM and run a trial.
#
#   scripts/s9/run-from-host.sh MINER [MINUTES]
#
# MINER is the miner's address. Pool and MUJINA_S9_* settings set here
# are passed to the trial. Braiins OS asks for the root password if one
# is set.
#
# With DETACH=1 the trial keeps running on the miner after this script
# returns, for soak tests of hours or days. Its progress goes to
# /tmp/mujina-trial.out and its log to /tmp/mujina.log on the miner; to
# end it early and hand the miner back to the stock miner:
#   ssh root@MINER 'kill $(cat /tmp/mujina-trial.pid)'
#
# The scripts hide the pool login in what they print, so the saved
# check-MINER.txt and trial-MINER.txt do not have it. They still have the
# pool's address, and check-MINER.txt has the miner's host name, which on
# Braiins OS usually ends in part of its MAC address. The file names
# carry the miner's address. With MUJINA_LOG=trace the trial output can
# also hold the pool's coinbase data, which can encode a payout address.
# A log copied from the miner by hand, such as /tmp/mujina.log, has the
# pool user in plain text.

set -eu
MINER=${1:?usage: run-from-host.sh MINER [MINUTES]}
MINUTES=${2:-10}
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=${BIN:-$HERE/../../target/armv7-unknown-linux-musleabihf/release/mujina-minerd}

[ -f "$BIN" ] || { echo "build first: just build-s9" >&2; exit 1; }

ssh "root@$MINER" 'sh -s' <"$HERE/check.sh" | tee "check-$MINER.txt"

echo "copying $(basename "$BIN") to $MINER:/tmp"
ssh "root@$MINER" 'cat > /tmp/mujina-minerd && chmod +x /tmp/mujina-minerd' <"$BIN"

envs="MINUTES=$MINUTES"
for v in $(env | sed -n 's/^\(MUJINA_[A-Z0-9_]*\)=.*/\1/p'); do
    eval "val=\$$v"
    envs="$envs $v='$val'"
done
if [ "${DETACH:-0}" = 1 ]; then
    ssh "root@$MINER" 'cat > /tmp/mujina-trial.sh' <"$HERE/trial.sh"
    # Braiins OS's busybox has no nohup or setsid, but it has
    # start-stop-daemon, which puts the trial in the background in a
    # session of its own. Without it, a background job with no terminal
    # still outlives the connection, since nothing sends it a hangup.
    run='exec sh /tmp/mujina-trial.sh </dev/null >/tmp/mujina-trial.out 2>&1'
    ssh "root@$MINER" "rm -f /tmp/mujina-trial.out; export $envs QUIET=1;
        if command -v start-stop-daemon >/dev/null; then
            start-stop-daemon -S -b -m -p /tmp/mujina-trial.pid \
                -x /bin/sh -- -c '$run'
        else
            sh -c '$run' & echo \$! >/tmp/mujina-trial.pid
        fi"
    # Wait for the trial to say it is running, or that it stopped.
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
        sleep 5
        ssh "root@$MINER" 'cat /tmp/mujina-trial.out 2>/dev/null' >"trial-$MINER.txt"
        grep -q '^trial: running' "trial-$MINER.txt" && break
    done
    cat "trial-$MINER.txt"
    if ! grep -q '^trial: running' "trial-$MINER.txt"; then
        echo "detached trial did not start on $MINER" >&2
        exit 1
    fi
    echo "detached: trial runs for $MINUTES minutes on $MINER"
    exit 0
fi
ssh "root@$MINER" "$envs sh -s" <"$HERE/trial.sh" | tee "trial-$MINER.txt"
