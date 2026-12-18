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
    # No terminal, so closing the connection sends no hangup, and nohup
    # covers a shell that would.
    ssh "root@$MINER" "$envs QUIET=1 nohup sh /tmp/mujina-trial.sh \
        </dev/null >/tmp/mujina-trial.out 2>&1 & echo \$! >/tmp/mujina-trial.pid"
    sleep 5
    ssh "root@$MINER" 'cat /tmp/mujina-trial.out' | tee "trial-$MINER.txt"
    echo "detached: trial runs for $MINUTES minutes on $MINER"
    exit 0
fi
ssh "root@$MINER" "$envs sh -s" <"$HERE/trial.sh" | tee "trial-$MINER.txt"
