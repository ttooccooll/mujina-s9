# mujina-minerd for the Antminer S9: hot bring-up test build

> This is a fork of mainline Mujina ([256foundation/mujina](https://github.com/256foundation/mujina)) that adds Antminer S9 support. It is not mainline or a Mujina distribution, and its work is meant to go upstream.

Static armv7 musl build of `mujina-minerd` from the `s9-hot-bringup`
branch at 2ba9e3e, for testing that change on hardware. The trial build
from `s9` is on the `s9-build` branch. SHA256SUMS has this build's
checksum.

This build adds a check after bring-up. From 45 to 180 seconds after a
chain comes up, its hash thread compares the sensor's chip and board
readings. A chip 18 °C or more above its board means the chain came up
hot, and the thread power cycles it and brings it up again, at most
three times in one run. The 18 °C default was measured at 550 MHz and
applies only while the chain's mean clock is 575 MHz or less.
`MUJINA_S9_HOT_GAP_C` sets a threshold for any clock, 0 turns the check
off, and `MUJINA_S9_HOT_BRINGUP_TRIES` sets the number of tries. A
restart now also finds the sensor again, a shutdown cuts a restart
short, and the tuner starts its counts over after one.

The scripts here hide the pool login in what they print.

Everything below describes the earlier trial build and still holds.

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
