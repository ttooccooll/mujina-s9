# Evidence for the S9 results

This folder holds the data behind [the S9 results
page](../antminer-s9-results.md). The means of the runs in `samples/`
can be recomputed with the script below, and the hot-chain counts from
the four tallies. The raw files of the other runs are not published; the
run index says which. The folder also has the investigation of one of
the faults the runs turned up, a chain that sometimes comes up hot; the
others are listed on the results page.

The folder is about 1.7 MB: 0.7 MB of gzipped samples and 0.9 MB of SVG
charts. It is here so the figures can be checked. It belongs to this
fork and is not meant for an upstream pull request.

| File | What it is |
|---|---|
| [stock-vs-mujina.md](stock-vs-mujina.md) | Stock Braiins OS against Mujina on four machines |
| [point-results.md](point-results.md) | Short runs at many clocks and voltages |
| [power.md](power.md) | Wall power and hashrate per watt, with every meter reading that survives |
| [hot-chain6-bringup.md](hot-chain6-bringup.md) | Why some bring-ups leave one chain hot on the plain S9 |
| [hot-chain-ramp.tsv](hot-chain-ramp.tsv) | 48 Mujina bring-ups comparing two clock ramps |
| [hot-chain-550.tsv](hot-chain-550.tsv) | 12 earlier Mujina bring-ups at 550 MHz / 8.4 V |
| [hot-chain-stock.tsv](hot-chain-stock.tsv) | 36 restarts of stock Braiins OS |
| [hot-chain-chip62.tsv](hot-chain-chip62.tsv) | 36 Mujina bring-ups testing chip 62: held at 487.5 MHz, against two control arms |
| `samples/` | Raw samples of 20 runs, gzipped JSON lines |
| `charts/` | Charts drawn from the samples, the tallies and the power readings |

## The machines

| Name | What it is |
|---|---|
| The S9i | Three boards, Braiins OS 21.04. Chains 6 and 8 have board-only NCT218 sensors, so their chip temperatures are the board reading plus 15 °C and a real chip could be hotter |
| The plain S9 | Three boards, Braiins OS 22.08.1. All three sensors read a chip. The only machine on a power meter (Kill A Watt, 113.9 V mains) |
| The one-board S9 | Braiins OS 22.08.1, one live board of three. Chip temperature is the board reading plus 15 °C |
| The damaged S9i | Braiins OS 21.09, one live board of three. Chip temperature is the board reading plus 15 °C |
| The SD-card S9 | A plain S9 booted from an SD card image that runs Mujina |

## How the runs were measured

[`scripts/s9/sample.py`](../../scripts/s9/sample.py) ran on another
computer and asked the miner for its state every 15 or 30 s, mostly
every 30. While Mujina ran it read Mujina's REST API; while stock
Braiins OS ran it read the stock miner's cgminer-style API. Both
hashrates are therefore each firmware's own estimate, not an outside
measurement. The accepted share counts are the check on them. The
SD-card S9's samples were recorded by a separate script from the same
Mujina API and converted to the same format.

Each line of a sample file is one JSON object:

| Field | Meaning |
|---|---|
| `t` | Time, Unix seconds |
| `fw` | `mujina`, `stock`, or `s9card` for the SD card image. `null` when nothing answered, with the reason in `error` |
| `ths` | Whole-miner hashrate, TH/s. Mujina's own estimate, or Braiins OS's one-minute average |
| `shares` | Shares since the miner started: submitted under Mujina, accepted under stock |
| `uptime_s` | Seconds since the miner process started |
| `chains` | Per hashboard chain (6, 7, 8): `board` and `chip` temperature in °C, and under Mujina `volts` (the voltage asked for, not measured; absent from the SD-card file) and `ths` |
| `fans` | Fan speeds in rpm. An S9 uses the first two of the four |
| `pct` | Fan duty in percent, SD-card file only |

The address of the miner was removed from every line. Nothing else was
changed, except in the SD-card file, which a different sampler recorded
and which was converted to this format; five of its lines were left out,
four where the miner did not answer and one at an uptime of 0 s. The
files still contain the first minutes of each run and, in several Mujina
files, a few stock samples from after the stock miner was put back.

### The five-minute rule

Every mean uses only samples whose `fw` is the firmware being described
and whose `uptime_s` is 300 or more, because the hashrate estimates
overshoot or climb in the first minutes. The mean is the plain average
of `ths` over those samples. "Settled hours" is the time from the first
such sample to the last, so a 24.0 h run counts 23.9 settled hours.

To recompute a mean:

```python
import gzip, json
name, fw = "s9i-24h-650-8.8", "mujina"
rows = [json.loads(line) for line in gzip.open(f"samples/{name}.jsonl.gz", "rt")]
kept = [r for r in rows if r["fw"] == fw and r["uptime_s"] >= 300]
print(sum(r["ths"] for r in kept) / len(kept), (kept[-1]["t"] - kept[0]["t"]) / 3600)
```

### Stock takes longer to settle

After a restart the Braiins autotuner can keep climbing for a few hours.
On the S9i a 2.5 h sample that began 13 minutes after a restart averaged
10.28 TH/s and was still rising. The settled S9i sample began 64 minutes
after the restart. The plain S9 did the same early on Dec 19: a
half-hour sample that began 1.7 h after a restart rose from about 10.6
to 11.5 TH/s and averaged 11.10, or 11.23 without its first five
minutes. The 11.23 is the figure earlier versions of the results page
used. The same machine gave 12.67 to 12.73 TH/s later that day and on
Dec 20. Its later stock samples, and those of the one-board S9 and the
damaged S9i, had quarter-by-quarter means within about 1.5 % of each
other, including a plain S9 sample that began 5 minutes after a restart.
For the S9i and the plain S9, compare with the stock samples marked
"settled".

## Run index

Firmware names are the commits on the `s9-build` branch that carry each
binary: 2f79621 was built from source c9a51eb, 86327d8 from a92dc6e and
52cc1cc from 3f29382. "Hottest" is the highest chip reading of the whole
run, with the sensor caveats above. Share counts depend on the pool's
share difficulty, so they cannot be compared between machines or
firmwares. A plain number is the count from the last sample for Mujina
runs. For stock runs and the SD-card S9, which were already running when
recording began, it is the increase from the first sample to the last;
"accepted" is from the log.

| Machine | Firmware | Setting | Start (UTC, 2026) | Run length, h | Settled hours | Mean TH/s | Shares | Hottest, °C | Evidence |
|---|---|---|---|---|---|---|---|---|---|
| S9i | Braiins OS 21.04 | autotuner, 900 W target, settled | Dec 20 21:19 | 5.0 | 5.0 | 10.91 | 358 | 90.0 | [sample](samples/s9i-stock-900w.jsonl.gz), [chart](charts/s9i-24h-650-8.8.svg) |
| S9i | Mujina 52cc1cc | 650 MHz / 8.8 V (note 8) | Dec 18 22:56 | 1.3 | 1.2 | 13.92 | 121 | 90.0 | raw file not published |
| S9i | Mujina 52cc1cc | 650 MHz / 8.8 V (note 8) | Dec 19 02:56 | 2.7 | 2.7 | 13.70 | 237 | 93.0 | raw file not published |
| S9i | Mujina 86327d8 | 650 MHz / 8.8 V, 1.3 % errors on chain 6 (note 9) | Dec 19 05:46 | 7.7 | 7.6 | 13.92 | 681 accepted, 0 rejected | 96.0 | [sample](samples/s9i-7.7h-650-8.8-86327d8.jsonl.gz) |
| S9i | Mujina 2f79621 | 650 MHz / 8.8 V | Dec 19 13:30 | 24.0 | 23.9 | 13.94 | 2182 accepted | 96.0 | [sample](samples/s9i-24h-650-8.8.jsonl.gz), [chart](charts/s9i-24h-650-8.8.svg) |
| S9i | Mujina 2f79621 | 650 MHz / 8.8 V, meant for 72 h, stopped at 97 °C (note 1) | Dec 21 02:21 | 19.4 | 19.4 | 13.94 | 1710 accepted, 0 rejected | 97.0 | [sample](samples/s9i-19h-650-8.8.jsonl.gz), [chart](charts/s9i-19h-650-8.8.svg) |
| S9i | Mujina 2f79621 | 550 MHz / 8.4 V (note 2) | Dec 22 14:50 | 72.0 | 71.9 | 11.72 | 5252 accepted, 1 rejected | 87.0 | [sample](samples/s9i-72h-550-8.4.jsonl.gz), [chart](charts/s9i-72h-550-8.4.svg) |
| S9i | Mujina 2f79621 | 600 MHz / 8.6 V | Dec 20 16:15 | 4.0 | 3.9 | 12.79 | 315 | 89.0 | [sample](samples/s9i-4h-600-8.6.jsonl.gz) |
| S9i | Mujina 52cc1cc | 483 MHz / 8.5 V, 88 °C fan target (note 3) | Dec 19 00:16 | 2.5 | 2.4 | 10.43 | 159 | 95.0 | raw file not published |
| plain S9 | Braiins OS 22.08.1 | autotuner, 1000 W target, still climbing | Dec 19 00:02 | 0.49 | 0.46 | 10.14 | 25 | 89.4 | raw file not published |
| plain S9 | Braiins OS 22.08.1 | the same, still climbing | Dec 19 01:40 | 0.49 | 0.49 | 11.10 | 22 | 90.0 | raw file not published |
| plain S9 | Braiins OS 22.08.1 | the same, settled | Dec 19 13:40 | 0.49 | 0.49 | 12.67 | 43 | 89.2 | raw file not published |
| plain S9 | Braiins OS 22.08.1 | autotuner, 1000 W target, settled | Dec 20 16:14 | 2.5 | 2.5 | 12.69 | 178 | 89.2 | [sample](samples/plain-s9-stock-1000w.jsonl.gz), [chart](charts/plain-s9-650-8.8-vs-stock.svg) |
| plain S9 | Braiins OS 22.08.1 | the same, metered | Dec 19 18:55 | 0.33 | 0.27 | 12.73 | 25 | 89.3 | raw file not published; [power.md](power.md) |
| plain S9 | Mujina 2f79621 | 650 MHz / 8.8 V, chain 6 hot (note 10) | Dec 19 14:10 | 0.49 | 0.41 | 13.60 | 43 | 92.3 | raw file not published |
| plain S9 | Mujina 2f79621 | 650 MHz / 8.8 V, metered | Dec 19 19:16 | 0.49 | 0.41 | 13.60 | 51 | 80.2 | [sample](samples/plain-s9-650-8.8-metered.jsonl.gz), [chart](charts/plain-s9-650-8.8-vs-stock.svg) |
| plain S9 | Mujina 2f79621 | 600 MHz / 8.8 V, metered | Dec 19 20:07 | 0.24 | 0.16 | 12.48 | 23, 1 rejected as a duplicate | 79.9 | raw file not published |
| plain S9 | Mujina 2f79621 | 600 MHz / 8.4 V, metered, chain 6 hot | Dec 19 20:24 | 0.24 | 0.16 | 11.22 | 15 | 80.0 | raw file not published |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.2 V, metered, failed and stopped | Dec 19 21:06 | 0.12 | 0.03 | 8.07 | 4 | 79.0 | raw file not published |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.4 V, metered, short | Dec 19 21:15 | 0.24 | 0.16 | 11.43 | 21 | 80.0 | raw file not published |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.4 V, metered, 3 h | Dec 20 18:46 | 3.0 | 2.9 | 11.42 | 207 | 80.2 | raw file not published |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.4 V, metered, fans pinned at 25 % | Dec 22 19:39 | 8.2 | 8.1 | 11.39 | 575 | 81.4 | [sample](samples/plain-s9-550-8.4-8h.jsonl.gz), [chart](charts/plain-s9-550-8.4-8h.svg) |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.4 V, chain 6 hot, stopped (note 11) | Dec 23 03:57 | 0.46 | 0.38 | 11.01 | 28 | 83.9 | raw file not published |
| plain S9 | Mujina 2f79621 | 550 MHz / 8.4 V, metered, fans on the controller (note 11) | Dec 23 04:28 | 9.2 | 9.2 | 11.38 | 726 | 80.2 | raw file not published |
| plain S9 | Mujina 2f79621 | 500 MHz / 8.2 V | Dec 19 21:36 | 0.16 | 0.07 | 10.28 | 17 | 79.8 | raw file not published |
| plain S9 | Mujina 2f79621 | 500 MHz / 8.0 V | Dec 19 21:47 | 0.16 | 0.08 | 8.59 | 8 | 80.2 | raw file not published |
| plain S9 | Mujina 2f79621 | Braiins' per-chip profile, 8.3 V | Dec 20 07:06 | 3.0 | 2.9 | 12.28 | 206, 1 rejected as stale | 80.2 | [sample](samples/plain-s9-per-chip-profile-8.3-3h.jsonl.gz) |
| plain S9 | Mujina 2f79621 | Braiins' per-chip profile, 8.3 V, repeat | Dec 20 10:09 | 6.0 | 5.9 | 11.92 | 463 | 80.2 | [sample](samples/plain-s9-per-chip-profile-8.3-6h.jsonl.gz) |
| plain S9 | Mujina 2f79621 | Braiins' per-chip profile, 8.3 V, metered | Dec 21 13:30 | 0.24 | 0.16 | 12.11 | 19 | 80.2 | raw file not published |
| plain S9 | Mujina 2f79621 | tuner from flat 550 MHz, 8.8 V | Dec 19 14:44 | 3.0 | 2.9 | 12.53 | 240 | 80.3 | [sample](samples/plain-s9-tuner-8.8-3h.jsonl.gz) |
| plain S9 | Mujina 2f79621 | tuner, 8.2 V, metered 1.5 h in | Dec 20 01:01 | 3.0 | 2.9 | 10.68 | 198, 1 rejected as a duplicate | 80.2 | raw file not published |
| plain S9 | Mujina 2f79621 | tuner from flat 550 MHz, 8.3 V, metered 1.5 h in, chain 6 hot (note 4) | Dec 20 21:48 | 14.0 | 13.9 | 10.08 | 938, 1 rejected as a duplicate | 80.3 | [sample](samples/plain-s9-tuner-8.3-14h.jsonl.gz) |
| plain S9 | Mujina 2f79621 | end-state profile of that run, 8.3 V, metered | Dec 21 13:49 | 0.24 | 0.16 | 10.82 | 20 | 80.2 | raw file not published |
| one-board S9 | Braiins OS 22.08.1 | autotuner | Dec 20 12:34 | 2.5 | 2.5 | 4.40 | 70 | 90.0 | raw file not published |
| one-board S9 | Braiins OS 22.08.1 | autotuner | Dec 20 20:52 | 5.0 | 5.0 | 4.41 | 142 | 91.0 | [sample](samples/one-board-s9-stock-5h.jsonl.gz) |
| one-board S9 | Braiins OS 22.08.1 | autotuner | Dec 23 14:29 | 6.0 | 6.0 | 4.42 | 193 | 91.0 | raw file not published |
| one-board S9 | Mujina 86327d8 | 650 MHz / 8.8 V | Dec 19 05:58 | 0.49 | 0.41 | 4.75 | 13 | 81.0 | raw file not published |
| one-board S9 | Mujina 2f79621 | 650 MHz / 8.8 V | Dec 19 13:30 | 0.49 | 0.41 | 4.49 | 14 | 81.0 | raw file not published |
| one-board S9 | Mujina 86327d8 | tuner, 8.8 V | Dec 19 06:32 | 3.0 | 2.9 | 5.05 | 116 | 81.0 | raw file not published |
| one-board S9 | Mujina 2f79621 | tuner, 8.8 V, from the clocks saved by the run above | Dec 19 14:04 | 3.0 | 2.9 | 5.37 | 95 | 81.0 | [sample](samples/one-board-s9-tuner-8.8-3h.jsonl.gz) |
| one-board S9 | Mujina 2f79621 | tuner from flat 550 MHz, 8.4 V (note 5) | Dec 22 20:21 | 18.0 | 17.9 | 4.58 | 528, 0 rejected | 81.0 | [sample](samples/one-board-s9-tuner-8.4-18h.jsonl.gz), [chart](charts/one-board-s9-tuner-18h.svg) |
| one-board S9 | Mujina 2f79621 | Braiins' 619 MHz profile, 8.1 V | Dec 20 05:00 | 0.49 | 0.41 | 4.01 | 10 | 82.0 | raw file not published |
| one-board S9 | Mujina 2f79621 | Braiins' 619 MHz profile, 8.2 V | Dec 20 04:27 | 0.49 | 0.41 | 4.43 | 15 | 81.0 | raw file not published |
| damaged S9i | Braiins OS 21.09 | one live board | Dec 20 13:04 | 2.5 | 2.5 | 2.69 | 919 | 61.0 | [sample](samples/damaged-s9i-stock-2.5h.jsonl.gz) |
| damaged S9i | Mujina 2f79621 | 600 MHz / 8.6 V | Dec 20 15:35 | 5.0 | 4.9 | 4.36 | 146 accepted, 0 rejected | 83.0 | [sample](samples/damaged-s9i-600-8.6-5h.jsonl.gz) |
| damaged S9i | Mujina 2f79621 | tuner from flat 550 MHz, 8.6 V (note 6) | Dec 20 21:38 | 14.0 | 13.9 | 4.61 | 354 accepted, 0 rejected | 83.0 | [sample](samples/damaged-s9i-tuner-8.6-14h.jsonl.gz) |
| damaged S9i | Mujina 2f79621 | 650 MHz / 8.6 V cold start, hashed nothing | Dec 20 12:10 | 0.24 | 0.16 | 0.00 | 0 | none read | raw file not published |
| SD-card S9 | Mujina, SD card image 0.1.0-dev | 550 MHz / 8.4 V, first 24 h (note 7) | Dec 22 19:27 | 24.0 | 24.0 | 11.82 | 1809 | 81.4 | [sample](samples/sdcard-s9-24h-550-8.4.jsonl.gz), [chart](charts/sdcard-s9-24h-550-8.4.svg) |

Notes:

1. The hottest chip, an estimate on chain 6, reached the test script's
   own 97 °C limit with the fans at 100 %, and the script stopped the
   run. 0.00 % errors.
2. 11 "Share dropped" warnings, 0.00 % errors. The mean of the hottest
   chip was 83.9 °C. The logged fan duty was 100 % for about the first
   62 h, while chain 6 read 81 to 87 °C against an 80 °C target, and 45
   % at the end, but the fans turned at about 3000 rpm throughout, apart
   from short dips to as low as 1860 rpm in the last four hours. The
   trial leaves Braiins OS's fan monitor running, and on this machine it
   also sets the fans, so this run says nothing about quiet operation.
   The last API sample shows 5251 shares; the log has 5252.
3. The run behind the quiet setting on the results page. Its mean of
   10.43 TH/s is 4 % below settled stock. The 95 °C came in the first 20
   minutes.
4. The hourly mean slid from about 10.7 TH/s in hours 2 and 3 to 9.4 at
   the end, as the tuner kept stepping chips past the voltage they
   needed. Chain 6 was hot for the whole run.
5. Started at a flat 550 MHz. 61 of 63 chips were at 650 MHz by about
   4.6 h and all of them by 5.5 h; two chips later spent some hours one
   step lower, between 8.2 and 16.7 h. 0.00 % errors. The two dead
   chains caused 3508 "Failed to assign task" errors and 1555 dropped
   chip results.
6. Its shares were only 85 to 87 % of what its hashrate predicts, and no
   cause was found. The 600 MHz run above it had 105 %.
7. The recorder started 16 minutes after Mujina did, and Mujina was
   restarted twice in the first 1.2 h; the last start then ran for the
   rest of the file. The share count adds the three starts together and
   leaves out the 20 shares found before recording began. The same
   machine went on without a restart to 116.9 h of uptime at 17:32 UTC
   on Dec 27, averaging 11.76 TH/s with a hottest reading of 80.75 °C
   after the first five minutes (it read 81.4 °C at 200 s of uptime);
   that longer log is not published. The card image is a development
   build that is not in this repository, so this run cannot be repeated
   from here.
8. Chain 6 had one chip missing after the clock was set and came up on
   the second try in the first of these runs and on the third in the
   other.
9. Stopped early to change builds. Chain 6 stood at 1.28 % errors at the
   end and chains 7 and 8 at 0.00 %. The later runs of this machine on
   2f79621 showed 0.00 %.
10. Chain 6's chip read 30 °C above its board, against 18.5 °C in the
    metered run at the same setting. The 92.3 °C was the first reading;
    after five minutes the hottest chip held between 88.6 and 88.9 °C,
    with the fan duty at 100 %.
11. The 9.2 h run was a second start. The first, half an hour earlier,
    came up with chain 6 hot (11.01 TH/s, fans near 5000 rpm) and was
    stopped, so the 9.2 h run's hashrate and power are for a healthy
    bring-up.

The metered windows in [power.md](power.md) are shorter than the runs
they sit in, so their means differ slightly: stock read 12.75 TH/s in
its window and 650 MHz / 8.8 V read 13.50. The [point
table](point-results.md) also averages later windows of the same runs,
for example 4.05 against 4.01 TH/s for Braiins' profile at 8.1 V.

The index is not complete. It leaves out runs that appear only in the
point table or in [stock-vs-mujina.md](stock-vs-mujina.md), one stock
sample of the one-board S9 that was cut off after 0.6 h, six Mujina runs
of about ten minutes, and the short bring-up tests for which no samples
were recorded.

The bring-up experiments on the plain S9 are not in the table either.
Their rows are in the four tallies described next, and their raw samples
are not published.

## Columns of the tallies

All temperatures are in °C and all times of day are UTC. "Gap" is chip
temperature minus board temperature on one chain. "Excess" is chain 6's
board temperature minus the mean of the boards of chains 7 and 8.

### hot-chain-ramp.tsv

48 cycles on Dec 27, the first started at 06:50 and the last at 14:07
UTC, 6 minutes each, one every 9 minutes, 550 MHz / 8.4 V. 32 columns:

| Column | Meaning |
|---|---|
| `run` | The UTC day and time the batch started (ddHHMM) |
| `cycle` | Cycle number, 1 to 48 |
| `arm` | `A`: flat broadcast ramp from 300 to 550 MHz. `B`: broadcast ramp to 500 MHz, then each chip stepped on its own to 550 MHz, except chip 0 at 512.5 MHz, so its `mean_mhz` reads 549 |
| `start` | Time the cycle started |
| `since_prev_s` | Seconds since the previous cycle ended |
| `status` | `clean` when no guard or error stopped the cycle |
| `verdict` | `HOT` when chain 6's gap is 19 °C or more on two samples in a row or on the last one, else `healthy` |
| `gap_first_s`, `gap_first` | Uptime of the first temperature reading, in seconds, and chain 6's gap then |
| `gap_max`, `gap_last` | Chain 6's largest and last gap |
| `onset_s` | Uptime at which the gap first held 19 °C or more, `-` if never |
| `ch6_chip`, `ch6_board`, `ch7_chip`, `ch7_board`, `ch8_chip`, `ch8_board` | Chip and board temperature per chain at the last sample |
| `ch6_excess` | Excess at the last sample |
| `fans_rpm` | Faster of the two fans at the last sample |
| `ths`, `ch6_ths`, `ch7_ths`, `ch8_ths` | Mean TH/s from 180 to 360 s of uptime, whole miner and per chain. The whole-miner figure is still settling and should not be compared; use the chain figures |
| `last_uptime_s` | Uptime at the last sample |
| `saved_clocks` | 1 when the log shows a start from saved per-chip clocks (arm B), else 0 |
| `clocks_tuned` | Times the tuner changed a clock. 0 in a valid cycle |
| `chainup6_s` | Seconds chain 6 took to come up |
| `chainup_mhz` | Clock logged when chain 6 came up |
| `mean_mhz` | Mean clock per chain, from the log |
| `error_pct` | Error rate per chain at the end, in percent |
| `valid` | `yes` when the log proves the arm's ramp and the cycle ran its full length. `short` (cycle 12) when the log proves it but the samples are incomplete |

### hot-chain-chip62.tsv

36 cycles on Dec 27 from 14:32 to 19:59 UTC, 6 minutes each, one every 9
minutes, 8.4 V, in the fixed order N N S C repeated nine times. The same
32 columns as `hot-chain-ramp.tsv`, with these differences:

| Column | Meaning |
|---|---|
| `arm` | `N`: chain 6's chip 62 held at 487.5 MHz, the other chips at 550. `S`: chain 6's chip 61, the sensor chip, held at 487.5 MHz instead. `C`: neither chip held. Every arm ramped by broadcast to 487.5 MHz and then stepped each chip to its own clock. In every arm chip 0 ran at 512.5 MHz instead, so that every step is a separate write |
| `status` | `clean`, or the message of the guard that stopped the cycle. The guard stopped cycles 15 and 36; their gap columns are empty, `verdict` is `unknown` and `valid` is `no` |
| `saved_clocks` | 1 in every arm, since every arm started from a tune file |
| `valid` | `yes` or `no`; no cycle was `short` |

The result is 0 hot bring-ups in 18 in arm N, against 5 in 16 in the two
control arms (one-sided Fisher p = 0.016). Cycles 15 (arm S) and 36 (arm
C) were stopped by the error guard at 30 s of uptime, before a verdict,
and are left out. Their one temperature reading looked healthy (gaps of
13.6 and 14.2 °C). Counting both as healthy gives 5 hot in 18 and p =
0.023; counting both as hot, 7 in 18 and p = 0.004. The conclusion does
not rest on leaving them out.

### hot-chain-550.tsv and hot-chain-stock.tsv

`hot-chain-550.tsv` has 12 Mujina cycles of 12 minutes at 550 MHz / 8.4
V, started between 13:52 and 16:22 UTC on Dec 23. `hot-chain-stock.tsv`
has 36 restarts of stock Braiins OS from 22:34 UTC on Dec 26 to 06:29
UTC on Dec 27; cycle 9 is the first one on Dec 27. Each row is one
reading, taken about 11 minutes after the start (13 minutes for the
later stock restarts). 17 columns, with the verdict in column 3:

| Column | Meaning |
|---|---|
| `cycle`, `start` | Cycle number and start time |
| `verdict` | `HOT` when chain 6's gap is 19 °C or more or its excess is 3.5 °C or more (or, for Mujina, the fans are at 40 % or more), else `healthy`. `no-api` when the miner did not answer. All four `HOT` rows also pass the gap rule on its own |
| `fan_pct`, `fan_rpm` | Fan duty in percent and speed of the faster fan |
| `ths` | Whole-miner TH/s |
| `ch6_chip`, `ch6_board`, `ch6_gap`, and the same for `ch7` and `ch8` | Chip and board temperature, and the gap |
| `ch6_excess` | Excess, as above |
| `status` or `alive` | Last column. Mujina: `clean` as above. Stock: how many chains the stock miner reports alive |

Cycle 12 of the stock tally is the unreadable one, so 35 of the 36
restarts count. The other columns of that row are `-`.

## Charts

| Chart | What it shows |
|---|---|
| [s9i-24h-650-8.8.svg](charts/s9i-24h-650-8.8.svg) | The S9i for 24 h at 650 MHz / 8.8 V, against settled stock |
| [s9i-72h-550-8.4.svg](charts/s9i-72h-550-8.4.svg) | The S9i for 72 h at 550 MHz / 8.4 V |
| [s9i-19h-650-8.8.svg](charts/s9i-19h-650-8.8.svg) | The S9i for 19.4 h at 650 MHz / 8.8 V, up to the stop at 97 °C |
| [plain-s9-650-8.8-vs-stock.svg](charts/plain-s9-650-8.8-vs-stock.svg) | The plain S9 at 650 MHz / 8.8 V, against settled stock |
| [plain-s9-550-8.4-8h.svg](charts/plain-s9-550-8.4-8h.svg) | The plain S9 for 8.2 h at 550 MHz / 8.4 V with the fans pinned at 25 % |
| [sdcard-s9-24h-550-8.4.svg](charts/sdcard-s9-24h-550-8.4.svg) | The SD-card S9's first 24 h at 550 MHz / 8.4 V |
| [one-board-s9-tuner-18h.svg](charts/one-board-s9-tuner-18h.svg) | The one-board S9 for 18 h with the tuner on at 8.4 V |
| [hot-chain-gap-by-cycle.svg](charts/hot-chain-gap-by-cycle.svg) | Chain 6's chip-to-board gap for each bring-up, Mujina and stock |
| [hot-chain-chip62-by-cycle.svg](charts/hot-chain-chip62-by-cycle.svg) | The same gap for each bring-up of the chip-62 experiment, by arm, with the two uncounted cycles marked |
| [power-per-th.svg](charts/power-per-th.svg) | J/TH of the metered points on the plain S9 |

The charts drop the first 5 min of every sample, so a mean can differ
from the index by 0.01 TH/s.

## What is not here

The samples of the runs marked "raw file not published" and of the
bring-up experiments are not here. Miner logs, trial output and
configuration snapshots are not published either, because they contain
pool logins and network addresses.
