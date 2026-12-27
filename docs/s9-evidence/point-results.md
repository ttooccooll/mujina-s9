# Clock and voltage points

Each row is one short or medium Mujina run (build 2f79621, Dec 19 to 21,
2026) at one voltage, on a flat clock ("550 flat") or a per-chip clock
profile given as its mean clock at the start and end of the run
("561->638"). The figures come from Mujina's own API and log, sampled
every 30 s, with the first minutes of each run dropped; "min" is the
length of the window that was averaged, in minutes.

How to read the columns:

- "run": the internal run name. The number after the last dash is the
  voltage. `b618` and `b594` replay Braiins OS's saved per-chip clocks
  for that machine (means 619 and 594 MHz); `p655`, `r626` and `t550end`
  replay a profile that Mujina's tuner had reached; `t`, `tcap`, `c`,
  `k` and `n` runs had the tuner on, except `c600-8.6` on the S9i, which
  was a fixed 600 MHz; `cozy25` had the fans pinned at 25 %.
- "board TH/s" is the whole-miner estimate. "chain TH/s" is a separate
  per-chain estimate. Its sum is usually a little higher than the board
  figure: between 1 % below and 2 % above it on the runs averaged over
  175 min or more, and between 2 % below and 6 % above it on the shorter
  ones.
- "theo TH/s" is what the end clocks would give if no nonce were lost
  (chips x 114 cores x clock). "yield %" is board TH/s over that.
- "hot C" is the hottest chip reading. On the one-board S9, the damaged
  S9i and chains 6 and 8 of the S9i it is the board sensor plus 15 °C,
  an estimate, not a chip measurement.
- "shares" are those found inside the averaged window, so they are fewer
  than the whole-run counts in the README. Those marked "test jobs" were
  found on Mujina's built-in test job source, not on a pool, and are
  scheduler counts. They are not accepted pool shares.
- "?" means the value was not recorded.
- `c500-8.2-live` is a ten-minute window inside `c500-8.2`, taken for
  the power meter 1.5 h in. The chips then averaged about 557 MHz, not
  the 500 in its label, so its theo and yield figures are too low and
  too high; at 557 MHz the yield would be about 93 %.
- `k537-8.2` started its chains at 531 to 534 MHz according to its log;
  the 595 in the profile column is left over from the run before it.
- `t550-8.3` and `p2-600-8.4` on the plain S9 ran with chain 6 hot, see
  [hot-chain6-bringup.md](hot-chain6-bringup.md), so their hashrates are
  lower than a healthy bring-up would give.

Points of 5 to 21 minutes can be off by several percent, and repeats of
the same setting differ by up to 3 points of yield in this table, so
small differences between rows mean little. Only the plain S9 was on a
power meter; its readings are in [power.md](power.md). The damaged S9i's
`f650` row is a cold start at 650 MHz that returned no nonces at all.
Its `n550p` run reported 4.61 TH/s, but its shares were only 85 to 87 %
of what that hashrate predicts.

| machine | run | V | profile MHz | board TH/s | chain TH/s | theo TH/s | yield % | err % | hot C | fan % | shares | restarts | min | status |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| one-board S9 | b618-8.0 | 8.0 | ? | ? | - | ? | ? | ? | ? | ? | ? | ? | 0 | failed: error_pct 4.17 on chain index 0 |
| one-board S9 | b618-8.1 | 8.1 | 619->619 | 4.05 | 6:4.09 | 4.44 | 91 | 0.00 | 82.0 | 13 | 5 | 0 | 21 | clean |
| one-board S9 | b618-8.2 | 8.2 | 619->619 | 4.44 | 6:4.52 | 4.44 | 100 | 0.00 | 81.0 | 15 | 8 | 0 | 21 | clean |
| one-board S9 | b618-8.2r | 8.2 | 619->619 | 4.39 | 6:4.53 | 4.44 | 99 | 0.00 | 81.0 | 14 | 34 | 0 | 55 | clean |
| one-board S9 | c550-8.0 | 8.0 | 595->626 | 3.93 | 6:3.89 | 4.50 | 87 | 0.00 | 81.0 | 12 | 75 | 0 | 175 | clean |
| one-board S9 | k600-8.0 | 8.0 | 626->585 | 3.43 | 6:3.38 | 4.20 | 82 | ? | ? | ? | 24 | 0 | 32 | stopped early: mid-range chips starved |
| one-board S9 | p655-8.1 | 8.1 | 655->655 | 3.44 | 6:3.53 | 4.70 | 73 | 0.36 | 81.0 | 16 | 21 | 0 | 55 | clean |
| one-board S9 | p655-8.2 | 8.2 | 655->655 | 4.47 | 6:4.55 | 4.70 | 95 | 0.00 | 81.0 | 18 | 29 | 0 | 85 | clean |
| one-board S9 | p655-8.2b | 8.2 | 655->655 | 4.38 | 6:4.41 | 4.70 | 93 | 0.01 | 81.0 | 18 | 92 | 0 | 235 | clean |
| one-board S9 | r626-8.2 | 8.2 | 626->669 | 4.33 | 6:4.45 | 4.81 | 90 | 0.05 | 81.0 | 18 | 59 | 0 | 145 | clean |
| one-board S9 | r626-8.2b | 8.2 | 669->673 | 3.81 | 6:4.02 | 4.83 | 79 | 0.00 | 81.0 | 20 | 20 | 0 | 40 | stopped early: tuner overshoot |
| one-board S9 | s550-8.0 | 8.0 | 550 flat | 3.49 | 6:3.66 | 3.95 | 88 | 0.00 | 74.0 | 10 | 1 | 0 | 5 | clean |
| one-board S9 | s550-8.2 | 8.2 | 550 flat | 3.76 | 6:3.86 | 3.95 | 95 | 0.06 | 79.0 | 10 | 1 | 0 | 5 | clean |
| one-board S9 | s550-8.4 | 8.4 | 550 flat | 3.90 | 6:4.11 | 3.95 | 99 | 0.00 | 81.0 | 11 | 0 | 0 | 5 | clean |
| one-board S9 | s550-8.6 | 8.6 | 550 flat | 3.95 | 6:4.03 | 3.95 | 100 | 0.00 | 81.0 | 13 | 3 | 0 | 5 | clean |
| one-board S9 | s600-8.0 | 8.0 | ? | 3.50 | - | ? | ? | 0.00 | 80.0 | 10 | 5 | 0 | 5 | clean |
| one-board S9 | s600-8.2 | 8.2 | ? | 4.31 | - | ? | ? | 0.00 | 81.0 | 14 | 1 | 0 | 5 | clean |
| one-board S9 | s600-8.4 | 8.4 | ? | 4.04 | - | ? | ? | 0.00 | 80.0 | 17 | 5 | 0 | 5 | clean |
| one-board S9 | s600-8.6 | 8.6 | ? | 4.35 | - | ? | ? | 0.00 | 81.0 | 21 | 2 | 0 | 5 | clean |
| one-board S9 | t550-8.0 | 8.0 | 557->595 | 3.61 | 6:3.58 | 4.28 | 84 | 0.04 | 79.0 | 10 | 72 | 0 | 175 | clean |
| one-board S9 | tcap655-8.2 | 8.2 | 561->638 | 4.43 | 6:4.46 | 4.58 | 97 | 0.00 | 81.0 | 17 | 297 | 0 | 655 | clean |
| damaged S9i | f600-8.6 | 8.6 | 600 flat | 4.34 | 7:4.40 | 4.31 | 101 | -, 0.00, - | 84.0 | 76 | 307 (test jobs) | 0 | 12 | clean |
| damaged S9i | f600-8.6p | 8.6 | 600 flat | 4.36 | 7:4.37 | 4.31 | 101 | -, 0.00, - | 83.0 | 78 | 144 | 0 | 295 | clean |
| damaged S9i | f650-8.6 | 8.6 | 650 flat | 0.00 | - | 4.67 | 0 | -, -, - | ? | 100 | 0 | 0 | 12 | clean |
| damaged S9i | n550-8.6 | 8.6 | 562->650 | 4.46 | 7:4.54 | 4.67 | 96 | -, 0.00, - | 83.0 | 82 | 14251 (test jobs) | 0 | 535 | clean |
| damaged S9i | n550p-8.6 | 8.6 | 561->649 | 4.61 | 7:4.60 | 4.66 | 99 | -, 0.00, - | 83.0 | 86 | 350 | 0 | 835 | clean |
| damaged S9i | v650-8.6 | 8.6 | 650->650 | 2.26 | 7:2.28 | 4.67 | 48 | -, 0.05, - | 83.0 | 75 | 170 (test jobs) | 0 | 12 | clean |
| plain S9 | a1-500-8.2 | 8.2 | 500 flat | 10.28 | 6:3.23 7:3.55 8:3.43 | 10.77 | 95 | 0.02, 0.01, 0.01 | 79.8 | 14 | 7 | 0 | 5 | clean |
| plain S9 | a2-500-8.0 | 8.0 | 500 flat | 8.59 | 6:2.77 7:3.17 8:2.89 | 10.77 | 80 | 0.05, 0.00, 0.02 | 80.2 | 11 | 6 | 0 | 5 | clean |
| plain S9 | b594-bos | 8.3 | 594->594 | 12.28 | 6:4.30 7:4.12 8:4.02 | 12.79 | 96 | 0.00, 0.04, 0.00 | 80.2 | 27 | 198 | 0 | 175 | clean |
| plain S9 | b594-bos2 | 8.3 | 594->594 | 11.92 | 6:4.30 7:4.03 8:3.84 | 12.79 | 93 | 0.00, 0.13, 0.00 | 80.2 | 27 | 458 | 0 | 355 | clean |
| plain S9 | b594-bos3 | 8.3 | 594->594 | 12.11 | 6:4.31 7:4.24 8:4.02 | 12.79 | 95 | 0.00, 0.01, 0.01 | 80.1 | 29 | 12 | 0 | 10 | clean |
| plain S9 | c500-8.2 | 8.2 | 550->595 | 10.68 | 6:3.66 7:3.60 8:3.54 | 12.82 | 83 | 0.02, 0.01, 0.00 | 80.2 | 22 | 191 | 0 | 175 | clean |
| plain S9 | c500-8.2-live | 8.2 | 500 flat | 11.18 | 6:3.65 7:3.64 8:3.64 | 10.77 | 104 | ? | ? | ? | 16 | 0 | 10 | clean |
| plain S9 | cozy25-8.3 | 8.3 | 572->572 | 11.29 | 6:3.57 7:3.80 8:3.78 | 12.32 | 92 | 0.00, 0.12, 0.00 | 81.0 | 25 | 13 | 0 | 10 | clean |
| plain S9 | k537-8.2 | 8.2 | 595->531 | 10.65 | 6:3.43 7:3.65 8:3.59 | 11.44 | 93 | 0.00, 0.00, 0.00 | 80.2 | 17 | 205 | 0 | 175 | clean |
| plain S9 | p1-600-8.8 | 8.8 | ? | 12.48 | - | ? | ? | 0.00, 0.00, 0.01 | 79.9 | 36 | 14 | 0 | 10 | clean |
| plain S9 | p2-600-8.4 | 8.4 | ? | 11.22 | - | ? | ? | 0.13, 0.00, 0.00 | 79.9 | 50 | 9 | 0 | 10 | clean |
| plain S9 | p3-550-8.2 | 8.2 | ? | 8.07 | - | ? | ? | 0.00, 0.00, 0.48 | 79.0 | 18 | 2 | 0 | 2 | failed: hashrate collapse at 8.2 V, chain 7 at half rate |
| plain S9 | p3b-550-8.4 | 8.4 | 550 flat | 11.43 | 6:3.78 7:3.96 8:3.87 | 11.85 | 96 | 0.00, 0.00, 0.00 | 79.9 | 21 | 14 | 0 | 10 | clean |
| plain S9 | r6-550-8.4 | 8.4 | 550 flat | 11.42 | 6:3.64 7:3.98 8:3.83 | 11.85 | 96 | 0.01, 0.00, 0.00 | 80.2 | 22 | 202 | 0 | 175 | clean |
| plain S9 | t500-8.2 | 8.2 | 510->550 | 10.69 | 6:3.52 7:3.63 8:3.57 | 11.85 | 90 | 0.00, 0.00, 0.00 | 80.3 | 16 | 187 | 0 | 175 | clean |
| plain S9 | t550-8.3 | 8.3 | 557->572 | 10.08 | 6:2.97 7:3.66 8:3.51 | 12.32 | 82 | 0.01, 0.00, 0.01 | 80.3 | 46 | 934 | 0 | 835 | clean |
| plain S9 | t550end-8.3 | 8.3 | 572->572 | 10.82 | 6:3.59 7:3.65 8:3.69 | 12.32 | 88 | 0.03, 0.01, 0.00 | 80.1 | 26 | 12 | 0 | 10 | clean |
| S9i | c600-8.6 | 8.6 | 600 flat | 12.79 | 6:4.23 7:4.29 8:4.38 | 12.93 | 99 | 0.00, 0.00, 0.00 | 89.0 | 100 | 310 | 0 | 235 | clean |
