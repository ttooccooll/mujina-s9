# Mujina on the Antminer S9: results

These are one person's results from [a fork of Mujina](../README.md)
that adds S9 support. They are not from the Mujina project or the 256
Foundation, and neither has checked them.

Five S9s have run the port. How it works is in the [board
document](../mujina-miner/src/board/antminer_s9.md), and the data behind
this page is in [s9-evidence](s9-evidence/README.md). Figures are as of
Dec 27, 2026, when the SD-card S9's run was still going.

## Summary

Mujina mines on the S9's own control board with all three hashboards,
189 BM1387 chips, with the fans, the PIC heartbeat and the thermal
limits handled by Mujina itself and its REST API reporting every board.

At a fixed 650 MHz and 8.8 V Mujina hashed 28 % more than settled
Braiins OS at a 900 W target on the S9i, and 6 to 7 % more than Braiins
OS at a 1000 W target on the plain S9. These are not equal-power
comparisons. On the plain S9, the only machine with a power meter, the
extra hashrate took 27 % more power, and at about equal power (1015 W
against 1021 W) Mujina made about 10 % less than stock. Stock did better
per terahash than every Mujina setting that was metered. No Braiins OS
run at a higher target was made.

| Machine | Stock firmware, power target | Stock, TH/s | Mujina setting | Hours | Mujina, TH/s | Difference | Wall power, J/TH |
|---|---|---|---|---|---|---|---|
| S9i, three boards | Braiins OS 21.04, 900 W | 10.91 | 650 MHz, 8.8 V | 24 | 13.94 | +28 % | not metered |
| | | | 600 MHz, 8.6 V | 4 | 12.79 | +17 % | not metered |
| | | | 550 MHz, 8.4 V | 72 | 11.72 | +7 % | not metered |
| Plain S9, three boards | Braiins OS 22.08.1, 1000 W | 12.69 (1021 W, 80 J/TH) | 650 MHz, 8.8 V | 0.5 | 13.50 metered, 13.60 whole run | +6 to +7 % | 1300 W, 96 |
| | | | 550 MHz, 8.4 V | 8.2 and 9.2 | 11.39 and 11.38 | -10 % | 1015 and 1017 W, 89 |
| | | | Braiins' per-chip clocks, 8.3 V | 3 and 6 | 12.28 and 11.92 | -3 and -6 % | 1053 W, 87, in a separate 15 min run at 12.11 TH/s |
| One-board S9 | Braiins OS 22.08.1, 1000 W | 4.40 to 4.42 | 650 MHz, 8.8 V | 0.5 | 4.49 | +2 % | not metered |
| | | | tuner on, 8.8 V, from saved clocks | 3 | 5.37 | +22 % | not metered |
| | | | tuner on, 8.4 V | 18 | 4.58 | +4 % | not metered |
| Damaged S9i, one live board of three | Braiins OS 21.09, 1000 W | 2.69 | 600 MHz, 8.6 V | 5 | 4.36 | +62 % | not metered |
| SD-card S9, three boards | no stock baseline | | 550 MHz, 8.4 V | 117, still running | 11.76 | | not metered |

Earlier versions of this page gave up to +34 % for the S9i and +15 % for
the plain S9 on one of two days. Those figures compared Mujina with
stock samples taken before Braiins OS's autotuner had settled (10.34 to
10.37 and 11.23 TH/s). Against settled stock the gains are +28 % and +6
to +7 %. They also gave the S9i's power target as 800 W; its own API
reports 900 W. The plain S9's 12.89 TH/s figure came from a 10-minute
run on an earlier build, with five minutes of settled samples, and is
left out; against settled stock it would be about +1.6 %.

How to read the table:

- Each mean leaves out the first five minutes after a miner starts,
  while the hashrate estimate settles. The hours are the length of the
  run. Figures come from the miner's own API, recorded by
  [`scripts/s9/sample.py`](../scripts/s9/sample.py), mostly every 30 s,
  and can be drawn with [`scripts/s9/chart.py`](../scripts/s9/chart.py).
- Accepted shares check the hashrate independently. At the pool's
  difficulty of 131,072, the 24 h, 72 h and 19.4 h runs on the S9i
  returned 102, 97 and 99 % of the shares their mean hashrate predicts.
- Braiins OS's autotuner aims at a power target, while Mujina ran the
  clock and voltage it was given. The plain S9's metered half hour is
  [charted against
  stock](s9-evidence/charts/plain-s9-650-8.8-vs-stock.svg).
- Most comparisons are with a stock run on another day. The S9i's 72 h
  run, for example, is set against stock from two days before.
- The half-hour runs are short. On the plain S9 an earlier half hour at
  650 MHz and 8.8 V on Dec 19, without the meter and with chain 6 hot,
  also averaged 13.60 TH/s. On the one-board S9 the same setting gave
  4.75 TH/s on an earlier build against the 4.49 in the table.
- The damaged S9i is not a fair comparison: two of its boards are dead,
  and why Braiins OS runs the third at only 2.69 TH/s is not known.

More detail: [stock against Mujina](s9-evidence/stock-vs-mujina.md) and
[the short clock and voltage points](s9-evidence/point-results.md).

## Power

A Kill A Watt meter was in line with the plain S9, on 113.9 V mains. The
watts are at the wall, so they include the power supply's losses and the
fans. Most rows are 10 to 15 minute windows, and the hashrate is the
miner's own figure; [power.md](s9-evidence/power.md) gives each window.
Unless a row names the tuner or per-chip clocks, every chip ran at the
same clock. Mujina's best settings use 8 to 12 % more energy per
terahash than stock (87 to 89 J/TH against 80).

| Setting | TH/s | Wall power | J/TH |
|---|---|---|---|
| Stock Braiins OS, 1000 W target | 12.75 | 1021 W | 80 |
| Braiins' per-chip clocks under Mujina, 8.3 V | 12.11 | 1053 W | 87 |
| Mujina's tuner, clocks near 550 MHz, 8.2 V | 11.18 | 968 W | 87 |
| 550 MHz, 8.4 V, 10 min | 11.43 | 1007 W | 88 |
| 550 MHz, 8.4 V, 3 h | 11.42 | 1010 W | 88 |
| 550 MHz, 8.4 V, 8.2 h, fans fixed at 25 % | 11.39 | 1015 W | 89 |
| 550 MHz, 8.4 V, 9.2 h, fans on the controller | 11.38 | 1017 W | 89 |
| Mujina's tuner from a flat 550 MHz, 8.3 V, 1.5 h in, with one hot chain | 10.79 | 995 W | 92 |
| That tuner run's final clocks, started fresh, 8.3 V | 10.82 | 1012 W | 94 |
| 650 MHz, 8.8 V | 13.50 | 1300 W | 96 |
| 600 MHz, 8.4 V, with one [hot chain](#bring-up-and-the-hot-chain) | 11.22 | 1072 W | 96 |
| 600 MHz, 8.8 V | 12.48 | 1206 W | 97 |
| 550 MHz, 8.2 V, failed: too little voltage | 8.07 | 952 W | 118 |

![Joules per terahash at each metered
setting](s9-evidence/charts/power-per-th.svg)

**650 MHz at 8.8 V, the default, draws about 1300 W at the wall.** That
is at or near the limit of the standard supply, which is rated 1200 W on
110 to 120 V mains. Whether the rating is for input or output has not
been settled.

Stock runs this machine at 8.05 to 8.10 V with a clock for each chip.
Per-chip clocks alone do not close the gap: Braiins' own clocks under
Mujina needed 8.3 V and took 87 J/TH. See
[Voltage](#voltage-and-the-per-chip-tuner).

Notes on the readings:

- The stock figure rests on a single meter reading; most Mujina rows
  have two or three. All of this is one machine.
- The 3 h, 8.2 h and 9.2 h rows divide the watts by the mean of the
  whole run. In the 15 minutes around the readings of the 8.2 h run the
  hashrate was 10.94 TH/s, which would make 93 J/TH, so differences of a
  few J/TH between rows mean little.
- The five readings of Dec 22 and 23, all at 550 MHz and 8.4 V, are in
  [power.md](s9-evidence/power.md) as they were taken. The readings of
  Dec 19 to 21 survive only as the table made from them.

With the fans fixed at 25 %, about 3300 rpm, the 550 MHz and 8.4 V point
held for 8.2 h with the hottest chip at 81.4 °C
([chart](s9-evidence/charts/plain-s9-550-8.4-8h.svg)).

## Stability

| Machine | Setting | Hours | TH/s | Hottest chip | Nonce errors | Shares accepted / rejected | How it ended |
|---|---|---|---|---|---|---|---|
| SD-card S9 | 550 MHz, 8.4 V | 116.9 | 11.76 | 81.4 °C | not in this log | not in this log | still running |
| S9i | 550 MHz, 8.4 V | 72.0 | 11.72 | 87 °C (estimate) | 0.00 % | 5252 / 1 | full time |
| S9i | 650 MHz, 8.8 V | 24.0 | 13.94 | 96 °C (estimate) | 0.00 % | 2182 / 0 | full time |
| S9i | 650 MHz, 8.8 V, earlier build 86327d8 | 7.7 | 13.92 | 96 °C (estimate) | 1.3 % on chain 6, 0.00 % on the others | 681 / 0 | stopped to change builds |
| S9i | 650 MHz, 8.8 V | 19.4 of 72 | 13.94 | 97 °C (estimate) | 0.00 % | 1710 / 0 | stopped by the trial's 97 °C guard |
| One-board S9 | tuner on, 8.4 V | 18.0 | 4.58 | 81 °C (estimate) | 0.00 % | 528 / 0 | full time |

- The 72 h run at 650 MHz did not finish. The fans were already at 100 %
  when the hottest chip reached the 97 °C limit set for the trial
  ([chart](s9-evidence/charts/s9i-19h-650-8.8.svg)). The [24 h
  run](s9-evidence/charts/s9i-24h-650-8.8.svg) at the same setting, with
  no restarts and all three chains up on the first try, had peaked at 96
  °C with the fans at full speed, so this S9i has no thermal margin
  there.
- The 1.3 % error rate on chain 6 in the 7.7 h run did not come back in
  the later runs in this table, on build 2f79621. The 7.7 h run itself
  had hourly means between 13.7 and 14.3 TH/s and no restarts or
  bring-up retries.
- The 72 h run at 550 MHz and 8.4 V did finish
  ([chart](s9-evidence/charts/s9i-72h-550-8.4.svg)), with single
  readings between 10.36 and 13.24 TH/s and hourly means between 11.5
  and 12.0. It logged 11 "Share dropped" warnings. The fan duty read 100
  % for about 62 h, while chain 6 read 81 to 87 °C against its 80 °C
  target, then 45 %, but the fans turned at about 3000 rpm throughout,
  apart from short dips to as low as 1860 rpm in the last four hours.
  The trial leaves Braiins OS's fan monitor running, and on this machine
  it also sets the fans, so this run says nothing about quiet operation.
- The S9i's temperatures are partly estimates. Its chains 6 and 8 report
  only the board, and the chips are taken to be 15 °C hotter. A real
  chip could be hotter than the figure shown. The one-board S9's figures
  are the same kind of estimate.
- The SD-card S9 boots Mujina from a card. At 17:32 UTC on Dec 27 it had
  been up 116.9 h with no reset in 27,857 checks by a separate watchdog,
  whose log is not published. The sampled [first 24
  h](s9-evidence/charts/sdcard-s9-24h-550-8.4.svg) averaged 11.82 TH/s;
  that file also holds two restarts from the setup, before the current
  stretch began. The card image is a development build that is not in
  this repository, so this run cannot be repeated from here.
- Every trial run from RAM ends by starting the stock miner again,
  however it ends, and writes nothing to the miner's flash.

## Running quieter, as a heater

An S9 in a living space is often wanted more for its heat than its
hashrate, and the noise is the problem. At a lower clock, and with a
higher temperature target, Mujina does not need the fans at full speed:

```bash
MUJINA_S9_FREQ_MHZ=483 MUJINA_S9_VOLTAGE=8.5 MUJINA_S9_TARGET_TEMP=88 \
    scripts/s9/run-from-host.sh 192.168.1.50 120
```

On the S9i this held 10.43 TH/s over 2.4 h, about 4 % below settled
stock. Once warm the fans turned at about 2050 rpm with the duty mostly
at 63 %, against about 3030 rpm at 650 MHz and 2160 rpm under stock. The
hottest chip, an estimate, settled at 88 °C after a 95 °C peak in the
first 20 minutes. The power was not measured.

Braiins OS's fan monitor was running here too, so the fan figures are
not Mujina's alone: early in the run the duty read 10 % while the fans
turned at about 3060 rpm. For a metered run with the fans fixed at 25 %
on another machine, see [Power](#power).

Earlier versions of this page said that 483 MHz and 8.5 V on the S9i
gave about what stock gives, or 0.8 % more. That compared its 10.43 TH/s
(2.4 h) with a stock sample of 10.34 TH/s, taken before the autotuner
had settled. Against settled stock (10.91 TH/s) it is about 4 % lower.

## Bring-up and the hot chain

Each S9i board came up with all 63 chips on the first try at 483, 550,
600 and 650 MHz, as did the one-board S9's live board at 483 MHz, once
both bring-up faults (items 2 and 3 [below](#what-was-learned)) were
fixed. In two later S9i runs at 650 MHz chain 6 had one chip missing
after the clock was set and came up on the second or third try; Mujina
power cycles the chain and retries by itself.

One bring-up problem has been traced to one chip on one machine and is
not yet fixed in the code. On the plain S9, some bring-ups leave chain 6
in a hot state that lasts until the chain is powered off and brought up
again. The counts before the chip-62 experiment described below:

| Bring-ups on the plain S9 | Hot |
|---|---|
| Mujina, chips at 550 MHz | 20 of 69 (29 %) |
| Stock Braiins OS restarts, its own per-chip clocks | 0 of 35 |

Of the 69, 60 bring-ups with 18 hot are in the published tallies ([ramp
experiment](s9-evidence/hot-chain-ramp.tsv), 14 of 48, and [first
count](s9-evidence/hot-chain-550.tsv), 4 of 12). The other 9, with 2
hot, are earlier single runs of 7 minutes to 14 hours that have no tally
file. There were 36 [stock restarts](s9-evidence/hot-chain-stock.tsv),
one of which could not be read. Stock showed none in 35 restarts
(one-sided Fisher p = 0.0002, against the ramp experiment's 14 of 48).

What the hot state looks like, over the 48 bring-ups of the ramp
experiment:

| Chain 6 | Healthy (34) | Hot (14) |
|---|---|---|
| Chip minus board temperature, first reading | 14.1 to 14.6 °C | 21.0 to 23.4 °C |
| Board temperature | 63.4 to 64.2 °C | 55.7 to 57.7 °C |
| Fans needed to hold the chip at its target | 3000 to 3120 rpm | 4020 to 4440 rpm |
| Hashrate | 3.63 TH/s | 3.43 TH/s (5.5 % lower) |

It is there at the first reading, at 30 s of uptime. No bring-up changed
from one state to the other later, and one hot cycle does not make the
next more likely. The error rate is no higher in the hot state, so the
chain loses nonces and does not return bad ones. The sensor chip itself
reads close to 79 °C either way, because the fans hold it there; the
cost shows in fan speed and hashrate, and Mujina's log does not report
it. The [chart by cycle](s9-evidence/charts/hot-chain-gap-by-cycle.svg)
shows the two groups with nothing between them.

### Ramp shape

The shape of the clock ramp was tested and does not explain it. Raising
all chips together to 550 MHz gave 8 hot of 24. Raising them together to
500 MHz and then stepping each chip on its own gave 6 of 24. The two
arms do not differ measurably (one-sided p = 0.38). The stepped ramp
does not remove the hot state, but 24 cycles per arm would probably have
missed a halving of the rate.

### Clock

The bring-ups at other clocks, at 8.0 to 8.8 V, point the same way as
the chip-62 experiment below, but there are few of them:

| Clock | Hot |
|---|---|
| Every chip at 500 MHz | 0 of 3 |
| Per-chip clocks, chain means of 531 to 594 MHz at the start | 0 of 6 |
| Every chip at 600 MHz | 1 of 2 |
| Every chip at 650 MHz | 2 of 3; the third read 18.9 °C, between the two groups |

### Chip 62

On this unit the evidence points to one chip run faster than it can
stand. Stock runs this board at a mean of 594 MHz, faster than Mujina's
550, but with a clock for each chip, from 443 to 663 MHz. The chip that
carries the temperature sensor, chip 61, runs at 549.5 MHz under stock,
the same as under Mujina. Its neighbour, chip 62, runs at 482.5 MHz
under stock and at 550 MHz under Mujina. An experiment that lowers only
chip 62, with two control arms and 36 cycles in all, tested this
directly on Dec 27 from 14:32 to 19:59 UTC:

| Arm, 36 cycles in the fixed order N N S C | Hot |
|---|---|
| N: chip 62 held at 487.5 MHz, the other chips at 550 | 0 of 18 |
| S: chip 61, the sensor chip, held at 487.5 MHz instead | 3 of 8 |
| C: neither chip held, chips at 550 MHz | 2 of 8 |

In every arm chip 0 of each chain ran at 512.5 MHz instead, so that each
clock step goes out as its own write.

With chip 62 held at 487.5 MHz, close to its stock clock of 482.5, there
were 0 hot bring-ups in 18, against 5 in 16 in the two control arms
(one-sided Fisher p = 0.016). Lowering the sensor chip instead did not
help: arm S was hot no less often than arm C (one-sided p = 0.86), and
its three hot cycles read the full gap of 22.5 to 22.6 °C, so cooling
the sensor chip did not hide the state. The one slower chip cost chain 6
nothing measurable: 3.64 TH/s in arm N against 3.66 in the healthy
control cycles.

Cycles 15 (arm S) and 36 (arm C) were stopped by the error guard at 30 s
of uptime, before a verdict, and are left out. Their one temperature
reading looked healthy (gaps of 13.6 and 14.2 °C). Counting both as
healthy gives 5 hot in 18 and p = 0.023; counting both as hot, 7 in 18
and p = 0.004. The conclusion does not rest on leaving them out. The
[chart by cycle](s9-evidence/charts/hot-chain-chip62-by-cycle.svg) shows
all 36, with these two marked by crosses, and the
[tally](s9-evidence/hot-chain-chip62.tsv) has a row for each.

Methods, the explanations ruled out and what to change in the code are
in [the hot-chain investigation](s9-evidence/hot-chain6-bringup.md).

## Voltage and the per-chip tuner

### Knee voltage

Each board has a clock above which its chips return fewer good nonces
than the clock should give, and that knee moves with voltage:

| Machine | Voltage | Knee |
|---|---|---|
| One-board S9 | 8.0 V | about 600 MHz |
| One-board S9 | 8.2 V | 655 to 660 MHz |
| Plain S9 | 8.2 V | 565 to 585 MHz |

On these two machines no knee showed at 8.6 to 8.8 V up to the highest
clocks tried. The damaged S9i is different: at 8.6 V and 650 MHz its
live board gave half its expected hashrate in one run and nothing from a
cold start. Close to the knee small changes matter: at 500 MHz, in 5 min
runs, the plain S9 gave 10.28 TH/s at 8.2 V (95 % of the expected
nonces) and 8.59 TH/s at 8.0 V (80 %).

### Voltage against Braiins OS

Mujina needs 0.2 to 0.26 V more than Braiins OS at the same per-chip
clocks, while its chips read 9 to 11 °C cooler. On the one-board S9,
Braiins' own 619 MHz profile gave 4.05 TH/s at 8.1 V and 4.44 TH/s,
level with stock, at 8.2 V; at 8.0 V it failed with 4.17 % errors. The
extra voltage is probably most of why stock is more efficient. There are
two possible causes: something in how Mujina drives the chips, or the
same setpoint giving different real voltages under the two firmwares. No
voltage was measured at the chips, so the cause is not known.

### Per-chip tuner

With `MUJINA_S9_TUNE=1` Mujina moves each chip's clock on its own: up
while the chip returns clean work, down when it starts to fail. It is
off by default. Set `MUJINA_S9_TUNE_FILE` to keep the clocks between
runs. The rules are in the [board
document](../mujina-miner/src/board/antminer_s9.md#tuning).

At low voltage the tuner can go past the knee and not come back. It
raises a chip that looks clean without checking whether the board total
still rises, and a chip once stepped down seldom gets another try: in
the Dec 20 runs, 0 of 122 chips that stepped down ever stepped up again
(in the 18 h run below, two chips did). In a 14 h run on the plain S9 at
8.3 V, the hourly mean slid from about 10.7 TH/s in the second hour to
9.4 at the end, as the tuner pushed some chips up to its 650 MHz cap and
others down to its 450 MHz floor. The run averaged 10.08 TH/s, against
11.4 for every chip at a fixed 550 MHz and 8.4 V. Chain 6 was also
[hot](#bring-up-and-the-hot-chain) for the whole run, which lowers the
average but does not explain the slide. In that run the tuner did worse
than one well-chosen clock, though at 0.1 V less. A limit on the clock
helps: on the one-board S9 at 8.2 V, the tuner capped at 655 MHz
averaged 4.43 TH/s over 11 h, with its best hour at 4.61 and the last
six hours at 4.44 to 4.49, level with stock and with a fixed 655 MHz
profile (4.47 and 4.38 TH/s in two runs).

At higher voltage it did better. On the one-board S9 at 8.4 V the tuner
started from a flat 550 MHz, not from the 650 MHz factory clocks its PIC
holds, and 61 of 63 chips were at 650 MHz, its limit, by about 4.6 h and
all of them by 5.5 h; two chips later spent some hours one step lower,
between 8.2 and 16.7 h. The run averaged 4.58 TH/s over 18 h
([chart](s9-evidence/charts/one-board-s9-tuner-18h.svg)).

On the same machine at 8.8 V with the limit at 750 MHz, a first 3 h run
on an earlier build, from the factory clocks of 650 MHz, averaged 5.05
TH/s. A second, starting from the clocks the first had saved (mean 731
MHz), ended at a mean of 748.6 MHz with 61 of 63 chips at the limit, and
averaged 5.37 TH/s over 3 h with no hardware errors. The power for that
was not measured.

On the plain S9 at 8.8 V, three hours from a flat 550 MHz took the
chains to means of 616 to 620 MHz. The run averaged 12.53 TH/s, and its
last half hour gave 13.2 TH/s with the hottest chip at 80 °C and the
fans at 35 to 38 %. That is close to the 13.5 to 13.6 TH/s of a flat 650
MHz, and the clocks were still rising when it ended.

### Two hashrate figures

Mujina reports a hashrate per chain and one for the whole miner, and
they differ. The sum of the per-chain figures is usually a little above
the total: between 1 % below and 2 % above on runs of about 3 h or more,
and between 2 % below and 6 % above on shorter ones. This page uses the
total, except where it names a chain.

## What was learned

Items 1 to 6 were found in the first days on real machines. Items 1 to 4
are fixed, and each fix is covered by a test against the simulated
chain, which models the FPGA core closely enough to have failed the same
way. Items 7 to 10 came out of the longer runs; the changes to Mujina
that 7 to 9 call for have not been made yet.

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

3. **Change the link speed before the clock.** Writing the PLL and then,
   straight after it, the new link speed let a chip still re-locking its
   PLL miss the link change. It stayed at 115,740 baud and went silent,
   and so did every chip behind it, since commands and replies pass from
   chip to chip. The FPGA's bad-CRC counter stayed at zero, so the
   replies were missing, not garbled. The chips' link speed comes from
   their 25 MHz oscillator, not the PLL, so Mujina changes it first at
   the reset clock, checks every chip answers, raises the clock in steps
   of 25 MHz and checks again. A board with chips missing is power
   cycled and brought up again.

4. **A temperature sensor may answer late.** The sensor hangs off chip
   61's I2C pins. On the S9i one board's sensor did not answer the first
   probes while the other boards were still coming up, and answered
   later. Mujina keeps probing, and holds the fans at full speed while a
   full board has no reading.

5. **Not every sensor reads the chips.** On the S9i, the boards with an
   NCT218 sensor report only the board temperature, and both Braiins OS
   and Mujina estimate the chips as the board plus 15 °C. On the board
   with a TMP451, the real difference was 15 °C at 650 MHz and 8.8 V but
   11 °C at 483 MHz and 8.5 V, so at low power the estimate can read
   high. It can also read low: on the plain S9 a hot chain's difference
   was 21 to 23 °C, which a board-only sensor cannot show.

6. **Hashrate estimates need a few minutes.** Mujina's estimate
   overshoots in the first minutes of a run (18 to 21 TH/s on a 14 TH/s
   S9i), so the means here leave out the start of each run. This comes
   from Mujina's shared estimator, not the S9 code, and affects every
   board.

7. **Start chips at or below the clock stock found for them.** Seen on
   one unit so far. Stock's saved profile on the plain S9 holds 16 of
   chain 6's 63 chips at or below 550 MHz, so one clock for the whole
   board overdrives them; with the one chip beside the sensor held at
   487.5 MHz, close to its stock clock, none of 18 bring-ups was hot
   where about 5 were expected.

8. **At most one chip per board, chip 61, is measured.** The hot chain
   is visible because something at or beside that chip runs hot. The
   same fault elsewhere on a board would show only as lost hashrate, so
   per-chip nonce counts belong in the log.

9. **The scheduler waits while boards come up.** This is a Mujina-wide
   item. A board's bring-up runs inside the scheduler's job assignment,
   so shares and telemetry stop for about 20 s while three boards start.
   A dead chain makes it repeat: on the damaged S9i, retries of its two
   dead chains blocked the scheduler for about 13 % of a 14 h run. The
   live board kept hashing and its shares were sent late.

10. **Let stock settle before comparing.** Braiins OS retunes after a
    restart, and a sample taken too early made Mujina look about 7
    points better than it is on the S9i and about 13 points on the plain
    S9.

## Known issues and limits

- Some bring-ups leave a chain hot, and Mujina neither detects nor
  corrects it: see [the hot chain](#bring-up-and-the-hot-chain).
- The default setting is hard on the supply and the cooling: about 1300
  W at the wall on the plain S9, and an estimated 96 to 97 °C on the S9i
  with its fans at 100 %.
- Mujina is less efficient than stock on the one metered machine: see
  [Power](#power).
- The tuner can lower a board's hashrate at low voltage: see [the
  tuner](#per-chip-tuner).
- A tuner hold meant for a starved chain can trap a group of weak chips
  at one clock; ten chips sat at 537.5 MHz for 13.5 h.
- Per-chip counters reset at every bring-up while the tuner keeps its
  old baselines, and a tuning round could, with low likelihood, read the
  clocks in the middle of a ramp. Both were found by reading the code.
- Saving the tune file drops the line of any chain that has no tuner at
  that moment, so saved clocks can be lost. Also found by reading the
  code.
- A tuned profile may not survive a cold start: on the damaged S9i 650
  MHz worked when the tuner reached it warm, but a cold start at 650 MHz
  hashed nothing.
- Dead chains are retried forever. On the one-board S9 two of them
  caused 3508 "Failed to assign task" errors and 1555 dropped chip
  results in 18 h. Set `MUJINA_S9_CHAINS` to the working connectors to
  avoid it.
- The damaged S9i's 14 h tuner run is not trusted: it reported 4.61
  TH/s, but the pool accepted only 85 to 87 % of the shares that
  predicts, and no cause was found. The table at the top uses its 600
  MHz run instead (146 shares, 0 rejected).
- The clock setting accepts up to 1200 MHz, far beyond what the chips
  can run.
- Voltages are setpoints: Mujina reports the voltage it asked for, and
  no board voltage was measured.
- The results come from five S9s, two of them with dead boards, and one
  power meter. Machines differ, so expect other numbers on yours.

## Trying it

**On 110 to 120 V mains, do not run an S9 at 650 MHz and 8.8 V, the
default, without checking its supply first.** On an S9 running Braiins
OS, start with the cooler setting that ran for 72 h on the S9i. From a
computer on the same network:

```bash
just build-s9
MUJINA_S9_FREQ_MHZ=550 MUJINA_S9_VOLTAGE=8.4 \
    scripts/s9/run-from-host.sh 192.168.1.50 10
```

This runs Mujina from the miner's RAM for 10 minutes, on the stock
miner's own pool if that is a Stratum V1 pool (otherwise set
`MUJINA_POOL_URL`), and starts the stock miner again afterwards. The
[board document](../mujina-miner/src/board/antminer_s9.md#trying-it) has
the details, the settings and how to run a soak test. Once the supply is
checked, leave out the two variables to try the default.

This is experimental code that sets the voltage and the fans, and 550
MHz at 8.4 V may not suit every board, so watch the first minutes. If a
board is dead, set `MUJINA_S9_CHAINS` to the connectors that work.

To compare with stock, sample Braiins OS once its hashrate has stopped
rising, which can take a few hours after a restart, and leave out the
first five minutes of the Mujina run.

The trial scripts hide the pool login in what they print, but the full
log on the miner still holds it, so check any log for your pool user
before you post it. The saved check and trial files do not have the
login, but they still hold the pool's address and, in the check file,
the miner's host name, and their names carry the miner's address.

## Still to do

- Start every chip at or below its known limit: a saved tune file, an
  imported stock profile, or a per-chip judgement before stepping up.
- Detect a hot chain after bring-up and bring it up again.
- Make the tuner stop at the board's peak, let chips recover, and choose
  the voltage as well.
- Run the tuner for days on a three-board machine with voltage to spare
  (8.6 to 8.8 V); the longest so far is 3 h.
- Leave dead chains out of the scheduler, or retry them without blocking
  it: on the damaged S9i the retries stalled it for about 43 s in every
  337.
- Find the cause of the 0.2 to 0.26 V gap, starting with a voltage
  measurement at a hashboard under both firmwares.
- Repeat the 650 MHz and 8.8 V comparison over days with a meter; the
  metered run lasted half an hour.
- Two items for Mujina itself, outside the S9 code: the hashrate
  estimate's start, and the scheduler, which stalls while boards come
  up.
