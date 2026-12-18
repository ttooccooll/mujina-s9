#!/bin/sh
# From a computer on the same network: check an S9, copy the build to
# its RAM and run a trial.
#
#   scripts/s9/run-from-host.sh MINER [MINUTES]
#
# MINER is the miner's address. Pool and MUJINA_S9_* settings set here
# are passed to the trial. Braiins OS asks for the root password if one
# is set.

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
ssh "root@$MINER" "$envs sh -s" <"$HERE/trial.sh" | tee "trial-$MINER.txt"
