# mujina-minerd for the Antminer S9: trial build

Static armv7 musl build of `mujina-minerd`, made with `just build-s9`
from the `s9` branch at a631025.
SHA256SUMS has its checksum.

This build runs the FPGA core at its real 100 MHz clock, as Braiins OS
21.04 does: UART divisor 107 at 115740 baud and 7 at 1.5625 Mbaud
(a 12.5 MHz UART base), and work time counted at 100 MHz. The first
build used 50 MHz figures, and no chip answered.

It also keeps probing for a board's temperature sensor when the first
probes go unanswered, rather than giving up after three.

To try it on an S9 running Braiins OS, from a computer on the same
network:

    export MUJINA_POOL_URL=stratum+tcp://pool.example.com:3333
    export MUJINA_POOL_USER=you.s9
    BIN=./mujina-minerd scripts/run-from-host.sh 192.168.1.50 10

The scripts are the ones in `scripts/s9` on the `s9` branch. They run the
binary from RAM for the given number of minutes and start Braiins OS's own
miner again afterwards. Nothing is written to the miner's flash.
