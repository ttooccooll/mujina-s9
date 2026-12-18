# mujina-minerd for the Antminer S9: trial build

Static armv7 musl build of `mujina-minerd`, made with `just build-s9`
from the `s9` branch at 7b9baa3.
SHA256SUMS has its checksum.

This build runs the FPGA UART from its 12.5 MHz clock (divisor 107 at
115740 baud, 7 at 1.5625 Mbaud), as Braiins OS 21.04 does. The build
before it used half that speed's divisor, and no chip answered.

To try it on an S9 running Braiins OS, from a computer on the same
network:

    export MUJINA_POOL_URL=stratum+tcp://pool.example.com:3333
    export MUJINA_POOL_USER=you.s9
    BIN=./mujina-minerd scripts/run-from-host.sh 192.168.1.50 10

The scripts are the ones in `scripts/s9` on the `s9` branch. They run the
binary from RAM for the given number of minutes and start Braiins OS's own
miner again afterwards. Nothing is written to the miner's flash.
