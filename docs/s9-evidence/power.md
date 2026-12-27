# Wall power and hashrate per watt

Every reading here was taken by hand from a Kill A Watt meter on the
plain S9's supply, on 113.9 V mains. No other machine was metered. The
watts are at the wall, so they include the power supply's losses and the
fans. The readings of Dec 19 to 21, 2026 exist only as the table in the
report written at the time, because the original note of them is lost;
the readings of Dec 22 and 23 are listed in full below. J/TH is watts
divided by the TH/s of the same window, except where a row says
otherwise.

Stock Braiins OS drew 1021 W for 12.75 TH/s, or 80 J/TH. Mujina's best
settings use 8 to 12 % more energy per terahash than stock (87 to 89
J/TH against 80). No Mujina setting measured so far beats stock on
efficiency.

## Metered points

All Mujina rows are build 2f79621. Dates are UTC.

| Setting | What was running | Date | Window | TH/s | W | J/TH | Note |
|---|---|---|---|---|---|---|---|
| Stock, 594 / 593 / 593 MHz mean, 8.05 to 8.10 V | Braiins OS 22.08.1, autotuner at 1000 W | Dec 19 | 10 min | 12.75 | 1021 | 80 | One reading. 12.69 TH/s over 2.5 h the next day |
| 650 MHz / 8.8 V | Mujina, flat clock | Dec 19 | 10 min | 13.50 | 1299 to 1301 | 96 | Two readings. 13.60 TH/s over the whole 0.49 h run |
| 600 MHz / 8.8 V | Mujina, flat clock | Dec 19 | 10 min | 12.48 | 1205 to 1208 | 97 | |
| 600 MHz / 8.4 V | Mujina, flat clock | Dec 19 | 10 min | 11.22 | 1072 to 1073 | 96 | This bring-up left chain 6 hot and 19 % below its rate at 8.8 V, see [hot-chain6-bringup.md](hot-chain6-bringup.md) |
| 550 MHz / 8.2 V | Mujina, flat clock | Dec 19 | 2.5 min | 8.07 | 952 to 953 | 118 | Failed point: chips below their voltage knee, chain 7 at half rate. Stopped at 7.5 min |
| 550 MHz / 8.4 V | Mujina, flat clock | Dec 19 | 10 min | 11.43 | 1006 to 1007 | 88 | |
| 550 MHz / 8.4 V, 3 h run | Mujina, flat clock | Dec 20 | 15 min, 2 h 51 min in | 11.50 | 1010 | 88 | Readings 1011, 1011, 1009 W. 11.42 TH/s over the 3 h, also 88 J/TH |
| 550 MHz / 8.4 V, 8.2 h run | Mujina, flat clock, fans pinned at 25 % | Dec 22 | whole run | 11.39 | 1015 | 89 | Three readings, 46 to 56 min in. Hottest chip 81.4 °C, about 3290 rpm. See the caveat below |
| 550 MHz / 8.4 V, 9.2 h run | Mujina, flat clock, fans on the controller | Dec 23 | whole run | 11.38 | 1017 | 89 | Two readings, 8 h 15 min in. Second start; the first, half an hour earlier, came up with chain 6 hot (11.01 TH/s, fans near 5000 rpm) and was stopped, so this is the figure for a healthy bring-up. See the caveat below |
| Tuner's own state, 8.2 V, about 557 MHz mean | Mujina, tuner on | Dec 20 | 10 min, 1.5 h in | 11.18 | 968 | 87 | Three readings, 968 to 969 W. The 3 h run averaged 10.68 TH/s |
| Tuner from flat 550 MHz, 8.3 V | Mujina, tuner on | Dec 20 | 15 min, 1.5 h in | 10.79 | 995 | 92 | Readings 993, 993, 999 W. The board later slid to about 9.4 TH/s, unmetered. Chain 6 was hot in this run |
| End-state profile of that run, replayed, 8.3 V | Mujina, fixed per-chip clocks | Dec 21 | 10 min | 10.82 | 1012 | 94 | 11.22 TH/s over the 15 min centred on the readings, which would be 90 J/TH |
| Braiins' per-chip profile, 594 MHz mean, 8.3 V | Mujina, fixed per-chip clocks | Dec 21 | 10 min | 12.11 | 1053 | 87 | Three readings, all 1053 W. 12.28 TH/s over 3 h and 11.92 over 6 h in longer unmetered runs |

## The readings of Dec 22 and 23

All five are at 550 MHz / 8.4 V. Times are UTC and approximate.

| Date | Time | W | Fans |
|---|---|---|---|
| 2026-12-22 | 20:25 | 1015 | pinned at 25 % |
| 2026-12-22 | 20:30 | 1016 | pinned at 25 % |
| 2026-12-22 | 20:35 | 1015 | pinned at 25 % |
| 2026-12-23 | 12:43 | 1017 | on the controller, settled at 26 % |
| 2026-12-23 | 12:44 | 1017 | on the controller, settled at 26 % |

## Caveats

- The stock figure of 1021 W is a single reading, and every comparison
  with stock rests on it.
- For the two long runs of Dec 22 and 23 the watts are paired with the
  mean of the whole run, not of the minutes around the readings. The
  hashrate estimate moves by several percent over a few minutes: the 15
  minutes centred on the readings gave 10.94 TH/s on Dec 22 and 11.44 on
  Dec 23, which would make 93 and 89 J/TH.
- The same noise applies to the 10-minute rows. Differences of a few
  J/TH between them are within what the choice of window can move.
- At 650 MHz / 8.8 V Mujina made about 6 to 7 % more hashrate than stock
  for 27 % more power.
- 650 MHz / 8.8 V drew about 1300 W at the wall. The standard supply is
  rated 1200 W on 110 to 120 V mains, so this is at or near its limit.
  Whether that rating is input or output power is not settled here.
- Mujina reports only the voltage it asked for. No chip voltage was
  measured, so 8.4 V under Mujina and 8.4 V under Braiins OS may not be
  the same voltage at the chips.
