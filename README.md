# mujina-minerd for the Antminer S9: trial build

> This is a fork of mainline Mujina ([256foundation/mujina](https://github.com/256foundation/mujina)) that adds Antminer S9 support. It is not mainline or a Mujina distribution, and its work is meant to go upstream.

Static armv7 musl build of `mujina-minerd`, made with `just build-s9`
from the `s9` branch at c9a51eb.
SHA256SUMS has its checksum.

This build runs the FPGA core at its real 100 MHz clock, as Braiins OS
21.04 does: UART divisor 107 at 115740 baud and 7 at 1.5625 Mbaud
(a 12.5 MHz UART base), and work time counted at 100 MHz. The first
build used 50 MHz figures, and no chip answered.

Bring-up changes the link speed before it raises the chips' clock, in
steps, and checks that every chip still answers after each, power
cycling the chain and starting over if any went quiet. It keeps the
core's WORK_TIME pulse, which also paces command frames, at its
smallest until the clock is set, and waits for queued frames to leave
before it changes the link speed, so low clocks such as 483 MHz come up.

A chain that fails bring-up is switched off for five minutes, a chain
that returns no good nonce for 90 s is brought up again, and the
board's status log shows each chain's chip error rate (`error_pct`).
A chain restarting does not count as a failed sensor, each chip steps
to its own clock at bring-up, and a board never read for ten minutes
shuts the machine down.

It also keeps probing for a board's temperature sensor when the first
probes go unanswered, rather than giving up after three, and holds the fans at full speed
while a full board has no temperature reading.

For a long soak test, `DETACH=1` runs the trial on the miner under
nohup, so it keeps going after the SSH connection closes. Stop it early
with `ssh root@MINER 'kill $(cat /tmp/mujina-trial.pid)'`; the stock
miner comes back either way.

`scripts/sample.py MINER` records hashrate, temperatures and fans once
a minute from mujina's API (run with `MUJINA_API_LISTEN=0.0.0.0`) or
the stock miner's, and `scripts/chart.py` draws those files side by
side.

To try it on an S9 running Braiins OS, from a computer on the same
network:

    export MUJINA_POOL_URL=stratum+tcp://pool.example.com:3333
    export MUJINA_POOL_USER=you.s9
    BIN=./mujina-minerd scripts/run-from-host.sh 192.168.1.50 10

The scripts are the ones in `scripts/s9` on the `s9` branch. They run the
binary from RAM for the given number of minutes and start Braiins OS's own
miner again afterwards. Nothing is written to the miner's flash.
