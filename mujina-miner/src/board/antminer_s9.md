# Antminer S9 Board Support

This document describes how mujina-miner runs an Antminer S9: what it
needs on the machine, how to build and try it, the settings, and how the
board code works.

## Overview

The S9 has a Xilinx Zynq-7010 control board and three hashboards, each a
chain of 63 BM1387 chips. Mujina runs on the control board's ARM cores,
in place of the stock miner. It talks to the hardware directly:

- The FPGA half of the Zynq moves work to the chains and nonces back.
  Each chain has four register blocks exposed through Linux UIO:
  `chainN-common`, `chainN-cmd-rx`, `chainN-work-tx` and
  `chainN-work-rx`.
- A PIC microcontroller on each hashboard sets the chain voltage. It
  sits on `/dev/i2c-0` at address `0x50 + N - 1` and cuts power to its
  board if it hears no heartbeat for about ten seconds.
- GPIO lines report which connectors have a board (`897 + N - 1`) and
  hold each chain in reset (`888 + N - 1`, low is reset).
- The fans are a fifth UIO block, `fan-control`: four tachometers and
  one PWM duty for all fans.
- The chip temperature comes from a TMP451 (or compatible) sensor that
  hangs off chip 61's I2C pins and is read through that chip. Boards
  with an NCT218 report only the board temperature, so, as Braiins OS
  does, the chips are taken to be 15 °C hotter; a TMP451 on the same S9i
  measured 15 °C at 650 MHz and 8.8 V but 11 °C at 483 MHz and 8.5 V. A
  sensor that does not answer at first is probed again, three times 5 s
  apart and then every 30 s: on a live S9i one board's sensor chip
  missed the first probes while the other chains were still coming up.

`N` is the connector number printed on the control board, 6, 7 and 8 on
a stock S9.

## Requirements

**The S9 must run Braiins OS.** Mujina uses the FPGA design (GPLv3) that
Braiins OS loads at boot, together with its kernel's UIO and I2C
drivers. Bitmain's stock firmware loads a different FPGA design that
this driver does not speak. Other S9 firmware built on Braiins OS may
work, but has not been tried.

Nothing has to be installed on the S9. The daemon is one static binary
that runs from `/tmp`.

## Building

The S9's ARM cores need an `armv7-unknown-linux-musleabihf` build. The
easiest way to cross-compile, including the C parts of the dependencies,
is [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild):

```bash
rustup target add armv7-unknown-linux-musleabihf
pip install ziglang
cargo install --locked cargo-zigbuild
just build-s9
```

The result is a static binary,
`target/armv7-unknown-linux-musleabihf/release/mujina-minerd`, about 11
MB. The S9 build leaves out the default `udev` and `tls` features: the
S9 has no USB hashboards, and the API client only talks plain HTTP to
the local daemon, so the binary needs no system libraries at all.

## Trying It

The scripts in `scripts/s9` run a trial without changing anything that
survives a reboot. Without the clock and voltage set below, Mujina runs
at 650 MHz and 8.8 V; read the caution in [Settings](#settings) first.
From a computer on the same network as the miner:

```bash
export MUJINA_POOL_URL=stratum+tcp://pool.example.com:3333
export MUJINA_POOL_USER=you.s9
export MUJINA_S9_FREQ_MHZ=550
export MUJINA_S9_VOLTAGE=8.4
scripts/s9/run-from-host.sh 192.168.1.50 10
```

This does three things over SSH:

1. `check.sh` reads what the daemon needs (FPGA blocks, I2C bus, GPIO
   lines, room in `/tmp`) and what the stock miner reports, so there is
   a baseline. It only reads.
2. The binary is copied to `/tmp`, which the trial checks is RAM.
3. `trial.sh` stops the stock miner with its own init script, runs
   mujina-minerd for the given number of minutes and starts the stock
   miner again, however the run ends. A reboot also brings the stock
   miner back.

Every `MUJINA_*` variable set on the host is passed to the trial. With
no `MUJINA_POOL_URL`, the trial mines to the first pool in the miner's
own `/etc/bosminer.toml` when that is a Stratum V1 pool, so the stock
run and the trial are compared on the same pool.

For a soak test of hours or days, `DETACH=1` starts the trial on the
miner in the background, so it keeps going after SSH disconnects; the
stock miner still comes back when it ends. To end it early:

```bash
ssh root@MINER 'kill $(cat /tmp/mujina-trial.pid)'
```

`sample.py` records the miner's hashrate, temperatures and fans once a
minute, from mujina's API (with `MUJINA_API_LISTEN=0.0.0.0`) or, when
that is not running, from the stock miner's API, so a stock baseline
and a trial are measured the same way. `chart.py` draws one or more of
those files side by side. The caution in [Settings](#settings) applies
to a soak test too, so this example sets 550 MHz and 8.4 V:

```bash
export MUJINA_S9_FREQ_MHZ=550
export MUJINA_S9_VOLTAGE=8.4
scripts/s9/sample.py 192.168.1.50 --hours 72 --out samples-stock.jsonl
MUJINA_API_LISTEN=0.0.0.0 DETACH=1 scripts/s9/run-from-host.sh 192.168.1.50 4320
scripts/s9/sample.py 192.168.1.50 --hours 72 --out samples-mujina.jsonl
scripts/s9/chart.py samples-stock.jsonl samples-mujina.jsonl -o s9.svg
```

Both scripts use only the Python standard library.

To run it by hand on the miner instead:

```bash
/etc/init.d/bosminer stop
MUJINA_S9=1 MUJINA_USB_DISABLE=1 MUJINA_POOL_URL=... \
    MUJINA_S9_FREQ_MHZ=550 MUJINA_S9_VOLTAGE=8.4 /tmp/mujina-minerd
```

The daemon finds the S9 by its `fan-control` UIO block, so `MUJINA_S9=1`
only forces it. `MUJINA_S9=0` turns the S9 board off.

## Settings

All settings are environment variables; `mujina-minerd --help` lists
them with their defaults. The default clock and voltage, 650 MHz and
8.8 V, are the S9's factory setting. Braiins OS's autotuner usually runs
lower: about 594 MHz and 8.1 V on the plain S9 measured here.

Check the supply before running the default 650 MHz and 8.8 V on 110 to
120 V mains. One S9 drew about 1300 W at the wall at that setting,
at or near the limit of the standard supply, which is rated 1200 W on
such mains. `MUJINA_S9_FREQ_MHZ=550` with `MUJINA_S9_VOLTAGE=8.4` drew
about 1015 W on the same machine.

| Variable | Default | Meaning |
|---|---|---|
| `MUJINA_S9_CHAINS` | `6,7,8` | Connectors to use. Empty connectors are skipped. |
| `MUJINA_S9_FREQ_MHZ` | `650` | Chip clock for every chip. |
| `MUJINA_S9_VOLTAGE` | `8.8` | Chain voltage while mining, 7.95 to 9.43 V. |
| `MUJINA_S9_OPEN_CORE_VOLTAGE` | `9.4` | Chain voltage while the cores are opened. |
| `MUJINA_S9_MIDSTATES` | `4` | Midstates per job. 4 is AsicBoost, 1 turns it off. |
| `MUJINA_S9_TICKET_DIFF` | `64` | Difficulty of the nonces the chips report. |
| `MUJINA_S9_QUEUE_JOBS` | `8` | Jobs queued in the FPGA. |
| `MUJINA_S9_ACCEPT_FEWER_CHIPS` | off | Mine on a board that answers with fewer than 63 chips. |
| `MUJINA_S9_HOT_GAP_C` | `18` up to 575 MHz | Bring a chain up again if its sensor chip reads this many °C or more above the board, 10 to 50. 0 turns the check off. Unset, a chain with a mean clock above 600 MHz is not checked; a value set here applies at any clock. |
| `MUJINA_S9_HOT_BRINGUP_TRIES` | `3` | Most times each chain is brought up again for running hot, 0 to 10. 0 only logs a hot chain. |
| `MUJINA_S9_TARGET_TEMP` | `80` | Chip temperature the fans aim for, in °C. |
| `MUJINA_S9_HOT_TEMP` | `95` | Fans at full speed from here. |
| `MUJINA_S9_DANGEROUS_TEMP` | `105` | All chains off from here. |
| `MUJINA_S9_FAN_PERCENT` | unset | Fixed fan duty instead of temperature control. |
| `MUJINA_S9_FAN_MIN_PERCENT` | `10` | Lowest duty the fan loop may choose. |
| `MUJINA_S9_MIN_FANS` | `1` | Fewer fans spinning than this turns all chains off. |
| `MUJINA_S9_TUNE` | off | Tune each chip's clock, see below. |
| `MUJINA_S9_TUNE_MIN_MHZ` | `500` | Lowest clock the tuner gives a chip. |
| `MUJINA_S9_TUNE_MAX_MHZ` | `750` | Highest clock the tuner gives a chip. |
| `MUJINA_S9_TUNE_STEP_MHZ` | `12.5` | One tuning step. |
| `MUJINA_S9_TUNE_FILE` | unset | Keeps tuned clocks between runs. |
| `MUJINA_S9_TUNE_FACTORY` | `1` | Start tuning from each chip's factory clock. |
| `MUJINA_S9_I2C` | `/dev/i2c-0` | I2C bus of the voltage controllers. |
| `MUJINA_S9_GPIO_ROOT` | `/sys/class/gpio` | Root of the sysfs GPIO tree. |

## How It Works

The code is in three places:

- `asic/bm1387`: the chip protocol, the job builder, the FPGA driver,
  the temperature sensor and the hash thread that runs one chain. A
  software model of a BM1387 chain (`sim.rs`) and of the FPGA
  (`fpga::fake`) let the tests run the whole path without hardware.
- `peripheral/s9_pic.rs`: the hashboard voltage controller, plus a fake
  that behaves like the real firmware, quirks included.
- `board/antminer_s9`: finds the boards, builds a hash thread per chain
  and runs the monitor that owns fans, heartbeats, thermal safety and
  tuning.

### Bring-up

Each chain comes up much the way Braiins OS brings it up:

1. Hold the chain in reset with its power off, then power it at 9.4 V.
2. Start the FPGA block, release reset and give the chips four seconds.
3. Count the chips and give each an address, in chain order.
4. Move chips and FPGA from 115740 baud to 1.5625 Mbaud, and check that
   every chip still answers.
5. Raise the clock from 300 MHz to its target in steps of 25 MHz or
   less, 20 ms apart, and check again that every chip answers.
6. Set the ticket mask, then send one job per core to open the cores.
7. Drop to the mining voltage.

If a check finds chips missing, the chain is power cycled and brought up
again, three tries in all.

A chain can also pass every check and still come up hot, with one chip
far above its board and 5 to 7 % less hashrate, until its next power
cycle. From 45 to 180 seconds after bring-up the hash thread compares
the two readings of the board's sensor. If the chip is 18 °C or more
above the board (`MUJINA_S9_HOT_GAP_C`), the chain is power cycled and
brought up again, at most three times in one run of the daemon
(`MUJINA_S9_HOT_BRINGUP_TRIES`). A chain that still comes up hot after
that is left mining, and the log says so. Healthy chains read 12 to 16
°C at 550 MHz and hot ones 21 to 23 °C. The gap grows with the clock: on
one S9 a chain that was not hot read 17 °C at 600 MHz, and such chains
read up to 24 °C at 650 MHz. So unless `MUJINA_S9_HOT_GAP_C` is set, a
chain is checked only while its mean clock is 575 MHz or less, which
leaves out the default 650 MHz. A board whose sensor gives no chip
reading is not checked, since its chip temperature is only an estimate.

The order of steps 4 and 5 matters. The first version wrote the 650 MHz
PLL value and then, straight after it, the new link speed. A chip still
re-locking its PLL could miss the link change; it stayed at 115740 baud
and went silent, and so did every chip behind it on the chain, since
commands and replies pass from chip to chip. On a live S9i this lost
chips 61 and 62 of one board at 650 MHz, and whole boards at 600 and
483 MHz, every time. The FPGA's bad-CRC counter stayed at zero, so the
replies were missing, not garbled. The chips' link speed comes from
their 25 MHz oscillator, not the PLL, so changing it first at the reset
clock is safe, and stock bosminer also starts its chips at a low clock
(336 MHz) and raises it later.

The core sends a command frame only on its `WORK_TIME` pulse, the same
pulse that times jobs. With the mining value set before the chips were
counted, the 63 set-address frames needed 63 job periods to leave: 183
ms at 650 MHz but 246 ms at 483 MHz. Bring-up waited at most 200 ms
before switching the core's link speed, so below about 595 MHz the last
frames, and the link change itself, went out at a speed the chips were
not yet listening at, and no chip answered. Like bosminer, the driver
now keeps `WORK_TIME` at its smallest until the clock is set, and waits,
with no short limit, for every queued frame to leave before it changes
the link speed, writes a clock step or counts replies.

The s9-io 1.0.2 core that Braiins OS 21.04 loads runs at 100 MHz, not
the 50 MHz older Braiins OS sources give. Its UART divides that by 8, so
the divisor is 107 at 115740 baud and 7 at 1.5625 Mbaud, and `WORK_TIME`
counts at 100 MHz. With the 50 MHz divisors the core talks at twice the
chips' speed and no chip answers; both figures were checked against the
registers bosminer set on a running S9.

The PIC is started first. The driver resets it, reads its factory data
block (read only), jumps from its loader to its application and checks
the application's version. A PIC with firmware it does not know is left
alone and its chain stays off.

### The monitor

Once a second the monitor:

- sends each PIC its heartbeat;
- reads each chain's temperature, treating a sensor that stops answering
  as a failure;
- decides on the fans: shutdown if a chip is at the dangerous mark, the
  fans stopped or a sensor failed; full speed if a chip is hot or the
  temperature is not known yet, including while any board long enough to
  carry a sensor has no reading; otherwise a PID loop toward the target,
  with the same gains Braiins OS uses and a 60 % floor for the first two
  minutes so a cold start does not overshoot;
- lets the tuner judge the chips, if tuning is on;
- publishes telemetry: fans, temperatures, chain voltages and hashrates.

A shutdown stops the hash threads, which power their boards off, then
switches every PIC off directly, and leaves the fans at full speed.
Should the daemon die instead, the PICs stop hearing heartbeats and cut
the power on their own within about ten seconds.

### Tuning

No two BM1387 chips are the same. One clock for a whole board has to
suit its weakest chip, which leaves most of the others below what they
can do. With `MUJINA_S9_TUNE=1` each chip gets its own clock:

- Tuning starts from each chip's own factory clock when the hashboard's
  PIC holds one. Bitmain's factory test can store a clock for every chip
  there, next to its count of bad cores. Mujina reads both (reading
  only) and starts each chip at its factory clock, within the tuning
  limits, instead of starting them all at the configured clock.
- A chip returns good nonces at a rate set by its clock, the ticket
  difficulty and how many of its cores work: about a quarter of a nonce
  a second at 650 MHz and difficulty 64 with all 114 cores. A chip the
  factory found with dead cores is expected to return that much less, so
  it is not stepped down for them.
- Fewer than 85 % of the expected rate, or more than 2 % of its nonces
  failing the ticket check, steps a chip down 12.5 MHz, and the clock it
  failed at becomes its ceiling.
- A clean chip, over 93 % of the expected rate with under 0.5 % errors,
  steps up one step, up to its ceiling and `MUJINA_S9_TUNE_MAX_MHZ`.
- A chip is judged only once it should have returned 400 nonces. At that
  count one standard deviation is 5 %, so the 85 % floor is three
  deviations down and a healthy chip is rarely stepped down by chance.
- Chips are judged against their own chain. If the whole chain returns
  less than half of what its clocks should give, the cause is upstream
  (no work from the pool, a stalled link), not the chips, and nothing
  moves.
- After twelve clean judgements in a row at its ceiling, a chip may try
  one step above it again, so one unlucky window or a hot afternoon does
  not cap a chip for good.
- Step-ups wait while the fans run at 90 % or more, or the hottest chip
  is within 5 °C of the hot mark.
- When a chain is brought up again, its chips go back to the clocks they
  started the run with and counting starts over. Their ceilings stay.

The FPGA paces work for the fastest chip on the chain, as Braiins OS
does, so no chip runs out of nonces; slower chips just get new work a
little early.

Each step is written only to the chips whose clock changes, and a clock
shared by every chip goes out as one broadcast. Tuned clocks can be kept
in `MUJINA_S9_TUNE_FILE` so a restart does not start over.

At low voltage the tuner can step past the board's best point and not
recover: in a 14 h run at 8.3 V, with one chain hot throughout, the
hourly mean fell from about 10.7 to 9.4 TH/s.

## Known issues and limits

The [results
page](../../../docs/antminer-s9-results.md#known-issues-and-limits) has
the full list with the measurements behind it. The main ones:

- On one S9, 20 of 69 bring-ups with the chips at 550 MHz left a chain
  running hot, with 5.5 % less hashrate from that chain, until it was
  powered off and brought up again. On that machine the evidence points
  to one weak chip run above its stock clock, as the [hot-chain
  document](../../../docs/s9-evidence/hot-chain6-bringup.md) describes.
  At mean clocks up to 575 MHz Mujina now looks for this after each
  bring-up and brings a hot chain up again, up to three times, see
  [Bring-up](#bring-up). Above that, the default 650 MHz included, it
  looks only if `MUJINA_S9_HOT_GAP_C` is set. It does not slow the weak
  chip down, so each new try can come up hot too. The check has not been
  tested on hardware yet.
- The default 650 MHz and 8.8 V is hard on the supply on 110 to 120 V
  mains, and took an S9i to an estimated 97 °C with its fans at full
  speed.
- On the one machine with a power meter, Mujina's best settings used
  8 to 12 % more energy per terahash than Braiins OS (87 to 89 J/TH
  against 80).
- The tuner has no voltage control and does not watch the board's total
  hashrate, so it can lower it.
- A chain that fails to come up is retried every five minutes, and
  shares and telemetry wait during each try. Leave dead boards out with
  `MUJINA_S9_CHAINS`.
- Boards with an NCT218 sensor give only an estimate of the chip
  temperature.

## Design Notes

These are the choices that are not obvious from the code alone.

- **The BM1387 sits beside `bm13xx`, not inside it.** It shares the
  CRC code and the board peripherals (`BoardPeripherals`, the reset line
  and voltage regulator traits). Its frames have no `0x55 0xAA`
  preamble, its responses are seven bytes, and on the S9 every frame
  goes through the FPGA's command and work queues rather than a serial
  port, so the `bm13xx` codec and hash thread do not fit it. The chip
  rolls neither versions nor midstates, so the job builder rolls them on
  the host: each job carries up to four midstates, one per block
  version, which is AsicBoost.
- **The PIC is never written.** The Bitmain and Braiins OS sources both
  carry commands to erase and rewrite the PIC's program. This driver
  has no erase or write command at all, reads the factory data block
  only, and refuses firmware versions it does not know rather than
  guessing.
- **The heartbeat is the dead-man switch.** The monitor, not the hash
  threads, sends heartbeats. If the monitor stalls, the PIC powers the
  board down by itself.
- **The PIC's parser is quirky, and the fake copies it.** The firmware
  parses commands one byte per I2C transaction and drops a command if a
  byte arrives while it is busy. The driver sends one byte per write
  with retries, and the fake PIC in the tests rejects anything else, so
  the tests fail if the driver ever batches bytes.
- **Sensor reads never write to the sensor.** Temperature is read
  through chip 61's I2C passthrough with the chain still mining; the
  driver only reads registers, so a sensor configured by earlier
  firmware keeps its setup.
- **New blocks void the FPGA queue.** On a new block the thread flushes
  queued work and bumps a generation counter, so nonces for old work are
  dropped rather than submitted as stale shares, and they are not
  counted against the chip that found them.
- **A failed chain does not stop the others.** A board that does not
  answer, or whose PIC does not start, is left off and logged; the other
  boards mine. A board that fails all three bring-up tries is switched
  off and not tried again for five minutes, so a flaky board cannot hold
  up the others on every new job.
- **A silent chain is restarted.** A chain fed work that returns no
  good nonce for 90 seconds, as after a power loss or a chip lock-up, is
  power cycled and brought up again. A healthy chain returns several
  good nonces a second even at its lowest clock.
- **A board restarting is not a sensor failure.** A chain that is off
  or being brought up again has no clocks, and the monitor treats its
  temperature as not known (fans at full speed) rather than as a sensor
  that stopped reporting, which would shut the whole machine down. A
  running board with no reading for ten minutes does shut it down,
  since nothing else would catch that board overheating.
- **Tuning cannot hold up the heartbeats.** The monitor waits at most
  three seconds for a hash thread to take new clocks.
- **The hash threads never wait on the scheduler.** A share the
  scheduler is not ready for is dropped and counted rather than waited
  on, since the scheduler may be waiting on that same thread.
- **A half-sent PIC command is cleared.** The PIC's parser does not look
  for a new command after a mismatch, so after any command that fails
  part way, the next one is preceded by a run of zero bytes.
- **The status log shows each board's error rate.** Every 30 s the
  board logs, per chain, the share of nonces that fail the chip's own
  ticket check since bring-up.
- **The whole board runs in tests.** The board tests run three simulated
  chains, a fake PIC bus, a fake sensor and fake fans through bring-up,
  mining, overheating, fan failure, tuning and shutdown.

## References

- Braiins OS open-source release (GPLv3): `bosminer-am1-s9` for the
  bring-up, fan and PIC sequences and `zynq-io-am1-s9` for the FPGA
  register map.
- Bitmain `driver-btm-c5` from the S9 bmminer sources (GPLv3): PLL table
  and voltage conversion.
- [DCENT_OS](https://d-central.tech/dcent-os/): S9 firmware, useful for
  comparing stock and tuned figures.
