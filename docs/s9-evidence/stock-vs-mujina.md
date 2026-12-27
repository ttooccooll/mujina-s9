# Stock Braiins OS against Mujina, per machine

Each row is the mean of one or two recorded runs, stock Braiins OS or
Mujina (build 2f79621), on the same machine between Dec 18 and 21, 2026.
Dates are UTC. The figures come from each firmware's own API, read every
30 s by `scripts/s9/sample.py`, with the start of each run dropped;
hours are the span of the samples that were kept. The chip temperature
mean is over all chains, and the maximum is the hottest single reading
in the window.

| machine | state | samples | hours | TH/s mean (min-max) | chip C mean (max) | fans rpm mean |
|---|---|---|---|---|---|---|
| S9i | stock Braiins OS 21.04 (Dec 18, 10 min) | 20 | 0.1 | 10.37 (10.22-10.47) | 85 (90) | 1690 |
| S9i | stock Braiins OS 21.04 (Dec 20, 2.5 h, not settled) | 290 | 2.4 | 10.31 (9.25-10.95) | 84 (91) | 2059 |
| S9i | stock Braiins OS 21.04 (Dec 20 evening, 5 h, settled) | 590 | 4.9 | 10.91 (10.69-11.13) | 85 (90) | 2157 |
| S9i | Mujina 650 MHz / 8.8 V, 24 h | 2858 | 23.8 | 13.94 (12.57-15.46) | 89 (96) | 3034 |
| S9i | Mujina 600 MHz / 8.6 V fixed (Dec 20 afternoon) | 468 | 3.9 | 12.80 (11.49-14.11) | 82 (89) | 3035 |
| one-board S9 | stock Braiins OS 22.08.1 (Dec 19 30 min + Dec 20 2.5 h) | 340 | 2.8 | 4.41 (4.29-4.53) | 89 (90) | 1679 |
| one-board S9 | stock Braiins OS 22.08.1 (Dec 20 evening, 5 h, settled) | 590 | 4.9 | 4.42 (4.30-4.60) | 89 (90) | 1800 |
| one-board S9 | Mujina fixed 655 profile / 8.2 V | 170 | 1.4 | 4.47 (3.97-5.06) | 80 (81) | 2310 |
| one-board S9 | Mujina stock profile 619 / 8.2 V | 158 | 1.3 | 4.40 (3.96-5.08) | 80 (81) | 2134 |
| one-board S9 | Mujina fixed 655 profile / 8.2 V, repeat (Dec 20) | 469 | 3.9 | 4.38 (3.56-5.00) | 80 (81) | 2320 |
| one-board S9 | Mujina tuner 400-655 from 550 / 8.2 V, 11 h (Dec 21) | 1309 | 10.9 | 4.43 (3.61-5.27) | 80 (82) | 2269 |
| damaged S9i | stock Braiins OS 21.09 (Dec 19 30 min + Dec 20 2.5 h) | 340 | 2.8 | 2.69 (2.66-2.74) | 60 (61) | 0 |
| damaged S9i | Mujina tuned 550->650 / 8.6 V, 9 h (test jobs, no pool) | 1068 | 8.9 | 4.46 (3.53-5.15) | 80 (81) | 2549 |
| damaged S9i | Mujina 600 MHz flat / 8.6 V (Dec 20) | 588 | 4.9 | 4.36 (3.32-5.70) | 80 (81) | 2436 |
| damaged S9i | Mujina tuner 400-650 from 550 / 8.6 V, 14 h (Dec 20-21 night) | 1668 | 13.9 | 4.62 (3.12-6.13) | 80 (81) | 2649 |
| plain S9 | stock Braiins OS 22.08.1 (Dec 19) | 81 | 0.7 | 12.70 (12.51-12.87) | 88 (89) | 2502 |
| plain S9 | Mujina stock profiles 594 / 8.3 V (3 h + 6 h) | 1057 | 8.8 | 12.04 (11.01-13.61) | 77 (80) | 3429 |
| plain S9 | stock Braiins OS 22.08.1 (Dec 20, 2.5 h) | 290 | 2.4 | 12.70 (12.50-12.89) | 88 (89) | 2530 |
| plain S9 | Mujina 550 MHz / 8.4 V fixed, 3 h (Dec 20) | 349 | 2.9 | 11.42 (10.50-12.20) | 78 (80) | 3074 |
| plain S9 | Mujina tuner 450-650 from 550 / 8.3 V, 14 h, chain 6 hot (Dec 20-21 night) | 1668 | 13.9 | 10.08 (8.64-11.72) | 72 (80) | 4595 |

Notes:

- These rows were made on Dec 21. They drop a little more of each run's
  start than the five-minute rule in the [README](README.md), so a mean
  can differ from the run index there by up to 0.02 TH/s, or 0.03 TH/s
  for the unsettled stock run. Later runs (the 72 h and 18 h runs and
  the SD-card S9) are only in the run index.
- Use the settled stock rows for comparisons. The S9i's 10.31 and 10.37
  TH/s were taken while the Braiins autotuner was still climbing after a
  restart; settled, the same machine gave 10.91 TH/s. The plain S9's
  first two stock samples, early on Dec 19, from which earlier versions
  of the results page took 11.23 TH/s, were also still climbing and are
  left out of the table; settled, it gave 12.70 TH/s.
- Braiins OS aims at a power target (900 W on the S9i, 1000 W on the
  plain S9). Mujina ran fixed clocks and voltages. These are hashrate
  comparisons, not hashrate per watt; for that see [power.md](power.md).
- Chip temperatures on the one-board S9, the damaged S9i and chains 6
  and 8 of the S9i are the board reading plus 15 °C.
- The trial leaves Braiins OS's fan monitor running, and on the S9i it
  also sets the fans, so the S9i's Mujina rows say nothing about quiet
  operation.
- The damaged S9i reports 0 rpm to Braiins OS at all times. Its 9 h
  Mujina row used the built-in test job source, so its hashrate is not
  backed by pool shares. The 14 h tuner row is, but the share count was
  only 85 to 87 % of what the hashrate predicts.
