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
| S9i, three boards | Braiins OS 21.x, autotuner at 800 W | 10.34 TH/s | 13.9 TH/s | +34 % |
| S9, three boards | Braiins OS 22.08.1 from SD card, autotuner at 1000 W | 11.23 TH/s | 12.89 TH/s | +15 % |
| S9, one board | Braiins OS 22.08.1 | 4.41 TH/s | 4.75 TH/s | +8 % |
| Same board, per-chip tuner (mean 731 MHz) | | 4.41 TH/s | 5.05 TH/s | +15 % |

Each figure leaves out the first five minutes of its run, while the
hashrate estimates settle, and comes from the miner's own API, recorded
by [`scripts/s9/sample.py`](../scripts/s9/sample.py) every 15 or 30 s
and drawn by [`scripts/s9/chart.py`](../scripts/s9/chart.py).

Braiins OS's autotuner aims at a power limit, while Mujina ran a fixed
650 MHz at 8.8 V, the S9's factory setting. So the difference is in
hashrate at the settings each firmware chose, not hashrate per watt.
Power has not been measured yet.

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
- On the one-board S9 the per-chip tuner ran for three hours. It moved
  the chips from 650 MHz to a mean of 731 MHz, 43 of 63 at 737.5 MHz,
  with no hardware errors and none of the 116 shares rejected; the
  last hour averaged 5.21 TH/s.
- Every run ends by stopping Mujina and starting the stock miner again,
  however it ends, and nothing is written to the miner's flash.
- Multi-day runs are next.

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

- Measure power at the wall against stock, so hashrate per watt can be
  compared.
- Run for days, with per-chip tuning on (`MUJINA_S9_TUNE=1`).
- Two items for Mujina itself, outside the S9 code: the hashrate
  estimate's start, and the scheduler, which stalls while the S9's
  three boards come up (no telemetry for about 20 seconds, then a burst
  of shares).
