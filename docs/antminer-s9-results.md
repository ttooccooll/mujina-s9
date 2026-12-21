# Mujina on the Antminer S9: Results

This is the record of how the S9 port has done on real machines: what
was run, what it measured and what was learned along the way. How the
port works is in the [board document](../mujina-miner/src/board/antminer_s9.md).
Longer runs are still going; this file is updated as they finish.

## Summary

Mujina mines on the S9's own control board with all three hashboards,
189 BM1387 chips, with the fans, the PIC heartbeat and the thermal
limits handled by Mujina itself and its REST API reporting every board.
On the S9i it held 13.9 TH/s, above the 13.5 TH/s Bitmain lists for the
S9, and on both full machines it out-hashed Braiins OS.

| Machine | Stock firmware | Stock | Mujina, 650 MHz, 8.8 V | Difference |
|---|---|---|---|---|
| S9i, three boards, 24 hours | Braiins OS 21.04, autotuner at 800 W | 10.37 to 10.9 TH/s | 13.94 TH/s | +28 to +34 % |
| S9, three boards, Dec 18 | Braiins OS 22.08.1 from SD card, autotuner at 1000 W | 11.23 TH/s | 12.89 TH/s | +15 % |
| Same S9, Dec 19 | the same | 12.67 TH/s | 13.60 TH/s | +7 % |
| S9, one board | Braiins OS 22.08.1 | 4.41 TH/s | 4.49 TH/s | +2 % |
| Same board, per-chip tuner | | 4.41 TH/s | 5.37 TH/s | +22 % |
| S9i, one working board of three | Braiins OS 21.09 | 2.69 TH/s | 4.36 TH/s at 600 MHz, 8.6 V | +62 % |

Stock Braiins OS on the S9i gave 10.37 TH/s on Dec 18 and 10.3 to 10.9
TH/s on Dec 20 as its autotuner settled again after a restart, so the
S9i's lead is given as a range. The second S9i has two dead boards, so
its row compares the one working board on each firmware; its Mujina
figure comes from a 4.9-hour run on the pool with 146 shares accepted
and none rejected.

Each figure leaves out the first five minutes of its run, while the
hashrate estimates settle, and comes from the miner's own API, recorded
by [`scripts/s9/sample.py`](../scripts/s9/sample.py) every 15 or 30 s
and drawn by [`scripts/s9/chart.py`](../scripts/s9/chart.py).

Braiins OS's autotuner aims at a power limit, while Mujina ran a fixed
650 MHz at 8.8 V, the S9's factory setting. So the difference is in
hashrate at the settings each firmware chose, not hashrate per watt.
Measured at the wall, Mujina at those settings is faster but uses more
power per terahash than Braiins OS; see [Power](#power).

## Power

Wall power on the plain three-board S9, read on a Kill A Watt by the
outlet at 113.9 V, so it includes the power supply and the fans. Each
reading was taken in a 10-minute window after 5 minutes of settling,
two or three readings per window, and the hashrate is the miner's own
figure over the same window. Untuned points run every chip at the same
clock; tuned points let Mujina set each chip's clock.

| Setting | TH/s | Watts | J/TH |
|---|---|---|---|
| Braiins OS 22.08.1, autotuner at 1000 W | 12.75 | 1,021 | 80 |
| Mujina, 650 MHz, 8.8 V | 13.50 | 1,299 to 1,301 | 96 |
| Mujina, 600 MHz, 8.8 V | 12.48 | 1,205 to 1,208 | 97 |
| Mujina, 600 MHz, 8.4 V | 11.22 | 1,072 to 1,073 | 96 |
| Mujina, 550 MHz, 8.4 V | 11.43 | 1,006 to 1,007 | 88 |
| Mujina, per-chip tuner, 8.2 V | 11.18 | 968 | 87 |
| Mujina, per-chip tuner from a flat 550 MHz, 8.3 V, 1.4 hours in | 10.79 | 993 to 999 | 92 |

The 550 MHz, 8.4 V point was read again on Dec 20 after three hours
and gave the same 88 J/TH (11.42 TH/s at 1,010 W).

A run at 550 MHz and 8.2 V was stopped: the machine fell to 8.07
TH/s, so that voltage is too low for a flat clock on this
machine.

Braiins OS gets its 80 J/TH from per-chip tuning. Its saved profile on
this S9, built over about 19 hours, runs the boards at 8.05 to 8.10 V
with each chip at its own clock, from 443 to 663 MHz and 594 MHz on
average. A single clock for every chip has to suit the weakest chip,
which is why Mujina's flat clocks lose hashrate as the voltage comes
down. Per-chip clocks are the way to close that gap. Mujina running
Braiins OS's own per-chip clocks at 8.3 V held 11.9 TH/s over six
hours with the chips at 80 °C and the fans at 27 %, 3 to 6 % below
stock's hashrate on the same clocks, because Mujina needed a little
more voltage for them. That state has not been metered, so no
efficiency figure is given for it. For
reference, the Hashrate Index lists the stock S9 at about 98 J/TH.


## Stability

- On Dec 18, 2026, the S9i ran Mujina for four hours in two stretches:
  650 MHz with the fans at full speed, then two hours at 483 MHz and
  8.5 V with an 88 °C temperature target. In the quiet stretch it averaged 10.43
  TH/s, about what stock gives, with the fans steady at 63 % and
  shares arriving at the rate its hashrate predicts. Braiins OS was put
  back between stretches and afterwards.
- On Dec 19 the S9i ran 7 hours 44 minutes at 650 MHz: 13.92 TH/s,
  hourly means between 13.7 and 14.3, 681 shares accepted and none
  rejected, with no restarts or bring-up retries. It was stopped only
  to move to a newer build, and a 24-hour run on that build follows.
- From 8:30 AM on Dec 19 to 8:30 AM on Dec 20 the S9i ran the current
  build for 24 hours at 650 MHz and 8.8 V: 13.94 TH/s, 2,182 shares
  accepted and none rejected, no hardware errors on any chain, no
  restarts, and all three chains up on the first try. The hottest chip
  peaked at an estimated 96 °C with the fans at full speed.
- Stock Braiins OS on the plain S9 gave 11.23 TH/s on Dec 18 and 12.67
  TH/s on Dec 19, on the same machine and settings, so Mujina's lead over
  stock is shown for both days rather than the better one.
- Every run ends by stopping Mujina and starting the stock miner again,
  however it ends, and nothing is written to the miner's flash.
- Longer runs, of several days, are next.

## Per-chip tuning

With `MUJINA_S9_TUNE=1` Mujina moves each chip's clock on its own,
up while the chip returns clean work and down when it starts to fail,
and only steps up while the hottest chip is more than 5 °C under the
hot mark and the fans are below 90 %. Clocks are saved, so the next
start picks up where the last one stopped.

- One-board S9, three hours from the clocks a first three-hour run had
  saved: the chips went from a mean of 731 MHz to 748.6 MHz, 61 of 63
  at the 750 MHz ceiling and two slower chips walked up on their own,
  one from 637.5 to 687.5 MHz. It averaged 5.37 TH/s with no hardware
  errors, 95 shares accepted and none rejected, the chips at 79 to
  81 °C and the fans at 35 to 43 %. Stock gave 4.41 TH/s at 90 °C.
- Three-board S9, three hours starting every chip at 550 MHz: the
  chains rose together to means of 616 to 620 MHz, one step about
  every 25 minutes, and the few chips that faltered stayed where they
  first did. The last half hour gave 13.20 TH/s with the hottest chip
  at 80 °C and the fans at 30 to 38 %, against 13.60 TH/s, 89 to 92 °C
  and full fans untuned at 650 MHz. Three hours was not long enough
  to reach this machine's ceiling from 550 MHz.
- Longer tuner runs show it overshoots. On the three-board S9 at 8.3 V,
  starting every chip at 550 MHz, the board peaked at 10.7 TH/s in the
  first three hours with the chips near 605 MHz. The tuner then kept
  pushing some chips up to its 650 MHz cap and others down to its
  450 MHz floor, and by the 14th hour the board had slid to 9.4 TH/s,
  below the 11.4 TH/s that a plain 550 MHz clock gives. The run itself
  was clean (938 shares, one rejected as a duplicate, chips at 80 °C).
  On the one-board S9 with the cap at 655 MHz it climbed to 4.61 TH/s,
  then eased back to 4.43 over 11 hours, level with stock and 10 °C
  cooler. The fix, a rule that judges the whole board rather than each
  chip alone, is on the list below.

## Running quieter, as a heater

An S9 in a living space is often wanted more for its heat than its
hashrate, and the noise is the problem. Set lower, Mujina keeps the
fans well below full speed:

```bash
MUJINA_S9_FREQ_MHZ=483 MUJINA_S9_VOLTAGE=8.5 MUJINA_S9_TARGET_TEMP=88 \
    scripts/s9/run-from-host.sh 192.168.1.50 120
```

On the S9i this held 10.43 TH/s over two hours, 0.8 % above stock
Braiins OS, with the fans at 63 % instead of 100 %.

## Bring-up at every clock

Each S9i board came up with all 63 chips on the first try at 483, 550,
600 and 650 MHz, and a plain S9 board at 483 MHz. The first builds did
not, and the reasons are below.

## What was learned

These are the problems hit on real machines, and their fixes. Each is
covered by a test against the simulated chain, which models the FPGA
core closely enough to have failed the same way.

1. **The FPGA core runs at 100 MHz, not 50.** Older Braiins OS sources
   give 50 MHz, and with those divisors the core talked at twice the
   chips' speed and no chip answered. The s9-io 1.0.2 core that Braiins
   OS 21.04 loads runs at 100 MHz: its UART divides that by 8, so the
   divisor is 107 at 115,740 baud and 7 at 1.5625 Mbaud, and `WORK_TIME`
   counts at 100 MHz. Both figures were read back from the registers
   bosminer set on a running S9.

2. **`WORK_TIME` also paces commands.** The core sends a command frame
   only on its `WORK_TIME` pulse, the same pulse that times jobs. With
   the mining value already set, the 63 set-address frames took 63 job
   periods to leave: 183 ms at 650 MHz but 246 ms at 483 MHz. Below
   about 595 MHz the link speed changed with frames still queued, and
   every board went dark, every time. A run at 483 MHz with two
   midstates, which halves `WORK_TIME`, came up cleanly and confirmed
   it. Like bosminer, Mujina now keeps `WORK_TIME` at its smallest until
   the clock is set, and waits for queued frames before it changes the
   link speed.

3. **Change the link speed before the clock.** Writing the PLL and
   then, straight after it, the new link speed let a chip still
   re-locking its PLL miss the link change. It stayed at 115,740 baud
   and went silent, and so did every chip behind it, since commands and
   replies pass from chip to chip. The FPGA's bad-CRC counter stayed at
   zero, so the replies were missing, not garbled. The chips' link
   speed comes from their 25 MHz oscillator, not the PLL, so Mujina
   changes it first at the reset clock, checks every chip answers,
   raises the clock in steps of 25 MHz and checks again. A board with
   chips missing is power cycled and brought up again.

4. **A temperature sensor may answer late.** The sensor hangs off chip
   61's I2C pins. On the S9i one board's sensor did not answer the
   first probes while the other boards were still coming up, and
   answered later. Mujina keeps probing, and holds the fans at full
   speed while a full board has no reading.

5. **Not every sensor reads the chips.** On the S9i, the boards with an
   NCT218 sensor report only the board temperature, and both Braiins OS
   and Mujina estimate the chips as the board plus 15 °C. On the board
   with a TMP451, the real difference was 15 °C at 650 MHz and 8.8 V
   but 11 °C at 483 MHz and 8.5 V, so at low power the estimate reads
   high and the fans run a little harder than they need to.

6. **Hashrate estimates need a few minutes.** Mujina's estimate
   overshoots in the first minutes of a run (18 to 21 TH/s on a 14 TH/s
   S9i), so the charts leave out the start of each run. This comes from
   Mujina's shared estimator, not the S9 code.

## Trying it

On an S9 running Braiins OS, from a computer on the same network:

```bash
just build-s9
scripts/s9/run-from-host.sh 192.168.1.50 10
```

This runs Mujina from the miner's RAM for 10 minutes, on the stock
miner's own pool, and starts the stock miner again afterwards. The
[board document](../mujina-miner/src/board/antminer_s9.md#trying-it)
has the details, the settings and the four-hour soak setup.

## Still to do

- Stop the per-chip tuner overshooting: judge a step by the whole
  board's hashrate, not each chip on its own.
- Leave dead chains out of the scheduler: on the S9i with two dead
  boards, retrying them stalled the scheduler for about 43 seconds in
  every 337.
- Run for days, with per-chip tuning on (`MUJINA_S9_TUNE=1`), long
  enough for a three-board machine to reach its ceiling.
- Two items for Mujina itself, outside the S9 code: the hashrate
  estimate's start, and the scheduler, which stalls while the S9's
  three boards come up (no telemetry for about 20 seconds, then a burst
  of shares).
