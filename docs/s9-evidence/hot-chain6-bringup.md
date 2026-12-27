# Hot bring-ups of chain 6 on the plain S9

The machine is the plain S9 (three boards, stock Braiins OS 22.08.1).
Mujina is build 2f79621 (source c9a51eb) at 550 MHz / 8.4 V unless a
line says otherwise; one early run at 650 MHz used build 52cc1cc. This
page uses every bring-up recorded on the machine up to Dec 27, 2026,
stock Braiins' logs and saved clock profile, and the bring-up code at
7ad083d. The tallies are [hot-chain-ramp.tsv](hot-chain-ramp.tsv),
[hot-chain-550.tsv](hot-chain-550.tsv) (the 12 cycles of Dec 23),
[hot-chain-stock.tsv](hot-chain-stock.tsv) and
[hot-chain-chip62.tsv](hot-chain-chip62.tsv); their columns are
described in the [README](README.md).

## Summary

Some Mujina bring-ups on this unit leave chain 6 hot, with about 5 %
less hashrate from it, until the chain is powered off and brought up
again. With the chips at 550 MHz this happened in 20 of the 69 bring-ups
recorded before the chip-62 experiment; stock Braiins OS, which sets a
clock for each chip, showed it in none of 35 restarts. On this unit the
evidence points to chip 62, the last chip of the chain and the neighbour
of the chip with the temperature sensor, which stock's tuner holds at
482.5 MHz and Mujina ran at 550. With only chip 62 held at 487.5 MHz
there were 0 hot bring-ups in 18, against 5 in 16 in the two control
arms (one-sided Fisher p = 0.016), while the shape of the clock ramp
made no measurable difference (8 hot of 24 with a flat ramp, 6 of 24
with a stepped one).

## What the measurements say

The table compares the 48 Mujina bring-ups of the ramp experiment on Dec
27 (6 minutes each, one every 9 minutes, stock restored in between) with
the 36 stock restarts of Dec 26 and 27, read by the same sensors. For
Mujina the chip-minus-board gap is the first reading, at 30 s of uptime,
and the other temperatures and the fans are the last. Stock was read
once per restart, 11 to 13 minutes after the start.

| | Healthy bring-up (34 of 48) | Hot bring-up (14 of 48) | Stock Braiins (35 readable of 36 restarts) |
|---|---|---|---|
| Fans to hold the hottest chip at 80 °C | 3000 to 3120 rpm (about 22 %) | 4020 to 4440 rpm (about 40 %) | 12 to 14 % (stock targets 89 °C) |
| Chain 6 chip minus board | 14.1 to 14.6 °C | 21.0 to 23.4 °C | 15.4 to 15.8 °C |
| Chain 6 board over chains 7 and 8 | 1.0 to 1.3 °C | 4.1 to 4.9 °C | 0.2 to 0.3 °C |
| Chain 6 hashrate, minutes 3 to 6 | 3.63 TH/s | 3.43 TH/s (5.5 % less) | |
| Chain 6 against the mean of chains 7 and 8 | 0.955 | 0.907 | |
| Chains 7 and 8 hashrate | 3.87 and 3.75 TH/s | 3.89 and 3.69 TH/s | |
| Chain 6 error rate at the end of the cycle | 0.00 to 0.74 % | 0.00 to 0.15 % | |
| Chains 7 and 8 chip temperatures | 75 to 77 °C | 63 to 68 °C (the fans run for chain 6) | |
| Mujina's own log | 63 chips, 550 MHz, 8.4 V | identical line for line | |

Other facts that any explanation has to fit:

- The state is complete at the first temperature reading, at 30 s of
  uptime, in all 14 hot cycles: gap 21.0 to 23.4 °C, against 14.1 to
  14.6 °C in all 34 healthy ones. No cycle ever moved from one group to
  the other.
- It lasts the whole run. One earlier run at 8.3 V stayed hot for 14
  hours.
- Every known cure was a full stop and a new bring-up. Nothing done to a
  running chain has cleared it. Rewriting chip 61's PLL from 550 to
  537.5 MHz during the hot run did not change its temperature gap (23.0
  °C before, 23.0 after).
- The lost hashrate is missing nonces, not bad ones: the error rate is
  no higher in hot cycles than in healthy ones.
- The extra heat is real and local. With the fans about 43 % faster,
  chain 6's board still reads 3.4 °C hotter against its siblings than in
  a healthy cycle, while the sensor chip's die reads 8.5 °C hotter
  against its own board. A die that warms far more than the board next
  to it points at a hot chip at or beside the sensor, not at a
  whole-chain effect such as a wrong rail voltage.
- One hot cycle does not make the next more likely. After a hot cycle
  the next was hot 4 times in 13; after a healthy one, 10 times in 34.
  The first 24 cycles had 7 hot, the last 24 had 7.
- Clock matters. Before the chip-62 experiment there were 83 recorded
  Mujina bring-ups on this unit (60 of them, 18 hot, are in the ramp and
  Dec 23 tallies; the other 23 are from earlier runs and are counted
  only here). The 23 earlier runs were at 8.0 to 8.8 V, not all at 8.4.
  Flat 500 MHz gave 0 hot of 3; per-chip clocks that held the weak chips
  low (chain means of 531 to 594 MHz at the start) 0 of 6; flat 550 MHz
  20 of 69; flat 600 MHz 1 of 2 (hot at 8.4 V, healthy at 8.8 V); flat
  650 MHz 2 of 3 (the third read a gap of 18.9 °C, just under the 19 °C
  threshold). The hot gap also grows with the clock: 21 to 24 °C at 550
  MHz, about 30 °C at 650.
- Chain 6 is the board with the most weak chips for stock Braiins too:
  stock's tuner holds 16 of its 63 chips at or below 550 MHz, against 3
  on chain 7 and 10 on chain 8. Mujina's shortfall follows the same
  order. If every core worked at 550 MHz a chain would make 3.95 TH/s;
  in the healthy cycles chain 6 was 8 % below that, chain 8 was 5 %
  below and chain 7 was 2 % below.
- Chain 8 shows a raised chip-to-board gap in the earlier runs at 650
  MHz / 8.8 V. That looks like a fixed offset at that clock, not chance,
  but it means other chains may not be free of the problem.

## The ramp experiment of Dec 27

The runs up to Dec 26 suggested a cause: every bring-up that had ramped
by broadcast only to 500 MHz and then stepped each chip to its own clock
had been healthy. The experiment tested the ramp shape on its own, with
no code change. It ran 48 cycles at 550 MHz / 8.4 V, 24 per arm in a
fixed balanced order (AABB repeated). Arm A was the flat broadcast ramp
from 300 to 550 MHz. Arm B was a broadcast ramp to 500 MHz followed by
per-chip steps to 550 MHz (every chip at 550 except chip 0 at 512.5 MHz,
so that the steps go out as individual writes). Both arms ran with
temperature guards in the test script and a separate watchdog process,
and every cycle's path was verified from its log.

All 48 cycles were valid (cycle 12, a healthy one in arm B, is marked
"short" in the tally because its samples are incomplete, though its log
proves the full run). The two arms do not differ measurably (8 and 6 hot
of 24, one-sided p = 0.38). The stepped ramp does not remove the hot
state, but 24 cycles per arm would probably have missed a halving of the
rate. The exact 95 % intervals are 16 to 55 % for arm A and 10 to 47 %
for arm B. The pooled rate, 14 of 48 (29 %, 17 to 44 %), is close to the
4 of 12 of Dec 23. Stock showed none in 35 restarts (one-sided Fisher p
= 0.0002).

The logs of the earlier runs show seven starts from saved per-chip
clocks. All seven were healthy, probably because they held the weak
chips at low clocks; the stepped ramp on its own made no measurable
difference. The count by clock above has six of them, because one, with
a mean of about 550 MHz, was counted in the 550 MHz group. Moving it
would make that group 20 hot of 68.

## Stock Braiins' clocks on this board

Stock's saved tuner profile (read from the unit, not modified) and its
live status show two things. First, stock does not run chain 6 slow. It
runs all three chains at a mean of about 594 MHz, at 8.05 V on chain 6
and 8.10 V on the others, at its 1000 W power target. The 36 stock
restarts ran this profile. Second, the per-chip clocks on chain 6 range
from 443 to 663 MHz. The chips that matter here:

- Chip 61, which carries the TMP451 and whose die the "chip" temperature
  is, runs at 549.5 MHz under stock and 550 MHz under Mujina, at a lower
  voltage under stock. If this chip's own clock caused the hot state,
  stock should show it too.
- Chip 62, the next and last chip in the chain and the sensor chip's
  neighbour, runs at 482.5 MHz under stock and 550 MHz under Mujina,
  67.5 MHz above the clock stock's tuner settled on at 8.05 V.
- Seven more chain 6 chips that stock holds at or below 500 MHz (chips
  48, 11, 29, 51, 54, 26 and 2) are far from the sensor in chain order.
  If they do under Mujina what chip 62 does, nothing but lost hashrate
  would show it.

Mujina's own tuner, in the runs where it had time to judge, also put
chain 6's chip 62 lowest near the sensor in most runs (437.5 to 512.5
MHz), though not in all: one run stepped it up to 625 MHz. A tuner's
judgement after half an hour is a weaker statement than stock's profile,
which took 33 iterations.

Two other observations fit chip 62 as well as chip 61. Chip 61 failed
its first tuner judgement in a hot run, and chips 60 to 62 share one
voltage domain. A hot chip 62 would heat chip 61's die through the
shared heatsink more than the board sensor, which is the asymmetry
measured.

## Explanations considered

- A weak chip beside the sensor chip, run above its limit, comes up in a
  bad state that draws power and returns few nonces. This fits the clock
  dependence, the onset at bring-up, the missing nonces without errors,
  the local heat, stock's immunity at the same sensor-chip clock, and
  the per-chip bring-ups that were never hot. Tested below.
- The bring-up sequence around the clock may still contribute: 114
  open-core jobs at full clock and 9.4 V, then one 1.0 V step down with
  work still flowing. Chip 62 went through that sequence 18 times at
  487.5 MHz without harm, so the sequence does not do it alone. Whether
  a gentler sequence would let the chip survive 550 MHz is untested. The
  open-core voltage can be set to 8.4 V by configuration to test it.
- A PLL left mis-locked by the broadcast ramp or by the divider change
  at 400 to 425 MHz cannot be fully separated from the first
  explanation, but the evidence is against it. A stepped per-chip ramp
  did not remove the hot state, and rewriting chip 61's PLL changed
  nothing. Every chip, 62 included, crossed the 400 to 425 MHz divider
  change in arm N below without harm, and the dividers do not change
  again up to 550 MHz, so a PLL fault would have to arise in chip 62
  alone between 487.5 and 550 MHz.
- These are excluded or nearly so: the ramp shape above 500 MHz as the
  whole cause (tested); a chip left at a lower clock (cooler, and the
  loss far too small); a voltage write racing a PLL write (sequential in
  one task); an address shift (the sensor is always found behind address
  61); the PIC leaving the board at 9.4 V (hashrate would rise, not
  fall); a flaky board on its own (stock was never hot, and one hot
  cycle does not make the next more likely); the sensor chip's own clock
  (arm S below held it at 487.5 MHz and was still hot 3 times in 8).

## The chip-62 experiment of Dec 27, and its result

This ran on the plain S9 at 8.4 V with the same guards: 36 cycles of 6
minutes, one every 9 minutes, three arms in the fixed order N N S C
repeated nine times. Every arm ramped by broadcast to 487.5 MHz and then
stepped each chip to its clock in a tune file. Chip 0 of each chain ran
at 512.5 MHz in every arm so that each clock step goes out as its own
write.

- Arm N (18 cycles) held chain 6's chip 62 at 487.5 MHz, close to its
  stock clock of 482.5, with the other chips at 550. At the earlier rate
  of 29 % the chance of 0 hot in 18 was 0.2 %.
- Arm S (9 cycles) held chain 6's chip 61, the sensor chip itself, at
  487.5 MHz instead. It was a control for masking: it cooled the very
  die that is measured, so if this arm had also shown no hot cycles, a
  zero in arm N would have proved little.
- Arm C (9 cycles) held neither chip: every chip but chip 0 ran at 550
  MHz. It is the same as arm B of the ramp experiment except that the
  broadcast ramp stopped at 487.5 MHz instead of 500.

Each cycle was read as in the ramp experiment: chain 6's chip-to-board
gap at 30 s of uptime, its maximum and its last value, and the per-chain
hashrate over minutes 3 to 6. The log had to show that the saved clocks
were loaded, that the mean clock matched the arm's file, that the tuner
changed nothing and that the boards were never shut down. The decision
rule was fixed before the run: arm N against arms S and C together,
one-sided Fisher.

The 36 cycles ran on Dec 27 from 14:32 to 19:59 UTC, and 34 are counted:

| Arm | Hot | 95 % interval for the hot rate |
|---|---|---|
| N: chip 62 held at 487.5 MHz | 0 of 18 | 0 to 18.5 % |
| S: chip 61, the sensor chip, held instead | 3 of 8 | 8.5 to 75.5 % |
| C: neither chip held | 2 of 8 | 3.2 to 65.1 % |

The result is 0 hot bring-ups in 18, against 5 in 16 in the two control
arms (one-sided Fisher p = 0.016). The pooled control rate, 31 % (11 to
59 %), is close to the 29 % of the earlier bring-ups. S lower than C:
one-sided p = 0.86. Arm S's three hot cycles read the full gap of 22.5
to 22.6 °C, so cooling the sensor chip did not hide the state.

Cycles 15 (arm S) and 36 (arm C) were stopped by the error guard at 30 s
of uptime, before a verdict, and are left out. Their one temperature
reading looked healthy (gaps of 13.6 and 14.2 °C). Counting both as
healthy gives 5 hot in 18 and p = 0.023; counting both as hot, 7 in 18
and p = 0.004. The conclusion does not rest on leaving them out. The
guard tripped on chain 6 error rates of 2.75 % and 1.52 % on the first
seconds of work.

The hot cycles looked like those of the ramp experiment. The gap was
22.0 to 22.6 °C at 30 s of uptime and 21.6 to 22.3 °C at the end, and
the board excess (chain 6's board over the mean of the other two) was
4.3 to 5.1 °C. Chain 6 made a mean of 3.41 TH/s (3.35 to 3.45)
against 3.65 (3.50 to 3.84) in the healthy cycles, with 0.00 % errors
on chain 6. One hot cycle was odd in another way: in cycle 35 (arm S)
chain 7 ran at 3.08 TH/s against 3.70 to 4.05 in every other counted
cycle, with no errors and a normal gap. The cause is not known.

The healthy cycles differed a little by arm. At the last sample the gap
was 13.4 to 13.6 °C in arm S, 14.2 to 14.4 in arm C and 15.0 to 15.2 in
arm N. At 30 s of uptime, which the [chart by
cycle](charts/hot-chain-chip62-by-cycle.svg) plots, it was 13.4 to 13.6,
14.2 to 14.8 and 15.1 to 15.6. The lower gap in arm S is the effect of
cooling the sensor chip itself. Why a slower neighbour reads as a
slightly warmer sensor die in arm N is not known. Arm N's board excess
was also a little higher, 1.7 to 1.8 °C against 1.1 to 1.3 in healthy
control cycles, far below the hot state's 4.3 to 5.1. The one slower
chip cost chain 6 nothing measurable: 3.64 TH/s in arm N against 3.66 in
the healthy control cycles (one chip in 63 at an 11 % lower clock is 0.2
% of the chain).

## What the bring-up code does

1. Reset asserted, hashboard power off for 1 s, set 9.4 V, power on, 2
   s.
2. FPGA init, slow link (115,740 baud), reset released, 4 s.
3. Broadcast read of the chip address register. Count the replies: 63 or
   more passes. The returned addresses are discarded.
4. Three chain-inactive frames, then 63 set-address frames back to back,
   sent once each, nothing read back.
5. One MISC_CONTROL broadcast carrying the new baud divisor, the
   multi-midstate flag and the core gate bit, all in one write that also
   changes the link speed. Not read back. (Bitmain's firmware writes the
   gate bit in its own frame after the baud change.)
6. Count replies again.
7. Broadcast PLL ramp: 300 to 550 MHz in 25 MHz steps, 20 ms apart,
   eleven frames, every chip at once. No readback, no lock check. The
   INFO log prints only the final step. Between 400 and 425 MHz the ramp
   switches the PLL's post-divider from 4 to 2 and the VCO from 1600 to
   850 MHz; neither public stock code does that during bring-up.
8. Count replies again. (This and steps 3 and 6 are the only checks in
   the whole sequence, and the link they use does not depend on the hash
   clock.)
9. Broadcast ticket mask, not read back. Braiins reads it back from
   every chip.
10. 114 open-core jobs at 550 MHz and 9.4 V. The nonces they return are
    discarded.
11. As soon as the job FIFO is empty, one PIC command drops the rail
    from 9.4 to 8.4 V in a single 1.0 V step, with a fixed 100 ms wait
    and no readback. The chips may still be finishing the last open-core
    job. Bitmain waits 1 s at 9.4 V first; the stock Braiins log shows
    it still at 8.4 to 8.7 V while it steps the chips up.
12. "Chain up" is logged with the commanded clock and voltage, and real
    work starts. Nothing is checked afterwards unless the whole chain
    returns no good nonce for 90 s.

Mujina counts good and bad nonces per chip, but the counts are not
logged and not in the API; only the tuner reads them. Every chip starts
at the one configured clock unless a saved tune file exists or, with the
tuner on, the board's PIC holds a factory clock for each chip. The tuner
runs on this unit started flat; their logs show bad-core counts read
from the PICs and no factory clocks. Chain 6 is always brought up first
(config order), so it has the shortest power-off and it is already
mining at 8.4 V while the other two boards go through their 9.4 V
bring-ups on the same PSU.

Stock does several things that Mujina does not. Both Bitmain's and
Braiins' firmware write a clock per chip from a measured profile, so no
chip runs above its own limit. Bitmain's firmware sends known-answer
work to every core of every chip after open-core and re-runs open-core
on any chain that falls short. Braiins reads the ticket mask back.
Closed Braiins ramps the voltage down from about 8.8 V while stepping
each chip's clock up in stages.

## What to change in Mujina, in order of expected value

1. Never run a chip above its known limit at bring-up. Start from
   per-chip clocks whenever any are known: the saved tune file from a
   previous run, an imported stock profile, or a quick per-chip
   judgement at a conservative clock before stepping up. Today a start
   without a tune file or factory clocks is flat at the configured
   clock, and the tuner takes half an hour to find out. The chip-62
   experiment supports this: holding that one chip at 487.5 MHz gave 0
   hot bring-ups in 18 on this unit, with chain 6 at its healthy
   hashrate.
2. Detect and redo. After "Chain up", compare each chain's chip-to-board
   gap with a stored per-unit, per-clock baseline (hot cycles sit at
   1.44 to 1.63 times the healthy gap; healthy runs with mixed per-chip
   clocks reach 1.17), and compare each chip's good-nonce count with the
   chain median at 5 and 10 minutes. On a flag, log it and bring that
   chain up again with a 5 to 10 s power-off, at most twice, or step the
   flagged chips down. Today bring_up retries only on an error, so a hot
   chain needs an explicit trigger. This works whatever the cause: at a
   hot rate of 29 %, two retries would leave about 2 %.
3. Hold 9.4 V for about a second after open-core with work still
   flowing, then lower the voltage in small steps. Bitmain waits a
   second; stock Braiins stays high while it steps the clocks.
   Configuration can test the open-core voltage at 8.4 V first.
4. Send the core gate bit in its own MISC_CONTROL write after the baud
   change, as Bitmain does, and read the ticket mask back as Braiins
   does.
5. Log what is readable: the 63 per-chip counts per chain at 5 and 10
   minutes and then hourly, the PLL register read back after the ramp,
   and the PIC's GET_VOLTAGE after the drop.
6. Keep one post-divider through the ramp (postdiv1 = 2 from 300 MHz up)
   so the VCO never jumps from 1600 to 850 MHz. Low priority, since the
   stepped ramp did not remove the hot state.

The tuner could name the affected chips in a hot cycle, which no log in
the current build can do: run it from 543.75 to 550 MHz with a fresh
tune file per cycle and read which chips it steps down.

## A separate tuner bug found on the way

The tuner's "starved" hold
(`mujina-miner/src/board/antminer_s9/tuner.rs`, lines 198 to 205 at
7ad083d) is computed over the chips that are due for judgement on that
tick, not over the whole chain. Once a group of weak chips has been
stepped down together they come due together, and if that subgroup
returns under half its expected nonces it is held at its clock forever
instead of being stepped down further. Ten chain 6 chips sat at exactly
537.5 MHz for 13.5 hours, and nine chain 8 chips at 512.5 MHz for 7.4
hours, through dozens of judgements each. The code contradicts its own
comments at lines 16 to 19 and 68 to 70 of the same file.

## Caveats

- All of this is one chip on one board of one machine. Whether per-chip
  limits help other boards has not been tested.
- The stock comparison stands at 0 hot in 35 readable restarts, all at
  stock's own per-chip profile. Stock at a flat 550 MHz was never tried
  and cannot be without changing stock's settings, so the comparison
  shows only that stock's per-chip profile was never hot.
- Chip 61 is the only chip on each board with a thermometer. Any other
  chip in the same state shows only as lost hashrate, which is why the
  count of weak chips per board and the hashrate shortfalls are the only
  evidence about the rest.
- The physical layout of the 63 chips on the board is not documented
  here, so "next to the sensor chip" means chain order (chips 60, 61,
  62). It says nothing about the chip across the row.
- Stock's profile was measured at 8.05 V; Mujina runs 8.4 V, which gives
  every chip more margin, not less. At stock's 8.05 V, chip 62 at 550
  MHz would probably come up hot at least as often.
- No BM1387 datasheet was found: the PLL lock time, the meaning of bit
  31 of the PLL register, and what a badly started core does
  electrically remain inferences. What happens inside chip 62 is not
  known.
