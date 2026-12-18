#!/usr/bin/env python3
"""Draw hashrate and chip temperature over time from sample.py files.

    scripts/s9/chart.py samples-A.jsonl [samples-B.jsonl ...] [-o chart.svg]
                        [--title TEXT] [--label NAME ...]

Each run is drawn from its own start, so a stock baseline and a mujina
run on the same machine line up hour for hour. A file that holds both
(stock, then a trial) is split where the firmware changes. Hashrate axes
start at zero, and gaps where the miner did not answer are left as gaps.
The output is a standalone SVG; on a Mac, `qlmanage -t -s 2000 -o .
chart.svg` makes a PNG of it.

Only the Python standard library is used.
"""

import argparse
import json
import os
from html import escape

W, H = 1600, 900
LEFT, RIGHT = 110, 60
BG, PANEL, GRID, TEXT, MUTED = "#0d1117", "#161b22", "#2a313c", "#e6edf3", "#8b949e"
COLOURS = {"mujina": ["#f7931a", "#ffd08a"], "stock": ["#58a6ff", "#a5d6ff"]}


def load(path):
    rows = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line:
                rows.append(json.loads(line))
    return rows


def split(rows):
    """Split a file where the firmware changes, e.g. stock before a trial.

    Samples where nothing answered stay with the run they fall in, so its
    gaps still show. A stretch of fewer than three samples is dropped.
    """
    runs, current, fw = [], [], None
    for r in rows:
        if r.get("fw") and fw and r["fw"] != fw:
            runs.append((fw, current))
            current = []
        fw = r.get("fw") or fw
        current.append(r)
    if current and fw:
        runs.append((fw, current))
    return [(fw, rs) for fw, rs in runs if sum(1 for r in rs if r.get("fw")) >= 3]


def nice_step(span, target):
    raw = span / target
    minutes = (1, 2, 5, 10, 15, 30)
    for step in [m / 60 for m in minutes] + [1, 2, 5, 10, 12, 24, 48, 100]:
        if step >= raw:
            return step
    return raw


def polyline(points, colour, width, dash=""):
    """Draw points, breaking the line wherever a point is None."""
    out, seg = [], []
    for p in points + [None]:
        if p is None:
            if len(seg) > 1:
                d = " ".join(f"{x:.1f},{y:.1f}" for x, y in seg)
                dash_attr = f' stroke-dasharray="{dash}"' if dash else ""
                out.append(
                    f'<polyline points="{d}" fill="none" stroke="{colour}" '
                    f'stroke-width="{width}" stroke-linejoin="round"{dash_attr}/>'
                )
            elif len(seg) == 1:
                x, y = seg[0]
                out.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="2" fill="{colour}"/>')
            seg = []
        else:
            seg.append(p)
    return out


def smooth(values, window):
    out = []
    for i, v in enumerate(values):
        if v is None:
            out.append(None)
            continue
        near = [x for x in values[max(0, i - window + 1) : i + 1] if x is not None]
        out.append(sum(near) / len(near))
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("files", nargs="+")
    ap.add_argument("-o", "--out", default="chart.svg")
    ap.add_argument("--title", default="Antminer S9: Mujina against stock firmware")
    ap.add_argument("--label", action="append", help="one per file, in order")
    ap.add_argument(
        "--settle",
        type=float,
        default=3,
        help="minutes at the start of each run left out of its average "
        "(default 3), while hashrate estimates settle",
    )
    ap.add_argument(
        "--smooth",
        type=int,
        help="samples in the hashrate average (default: about 1/150 of the run)",
    )
    a = ap.parse_args()

    runs = []
    for i, path in enumerate(a.files):
        label = a.label[i] if a.label and i < len(a.label) else None
        for fw, rows in split(load(path)):
            runs.append({"rows": rows, "t0": rows[0]["t"], "fw": fw, "label": label})
    if not runs:
        raise SystemExit("no samples")

    hours = max((r["rows"][-1]["t"] - r["t0"]) / 3600 for r in runs) or 1 / 60
    ths_max = max(
        (row.get("ths") or 0) for r in runs for row in r["rows"] if row.get("fw")
    )
    ths_top = max(2, (int(ths_max / 2) + 1) * 2)
    temps = [
        c.get("chip")
        for r in runs
        for row in r["rows"]
        for c in (row.get("chains") or {}).values()
        if isinstance(c.get("chip"), (int, float))
    ]
    t_top = max(100, (int(max(temps or [0]) / 10) + 1) * 10)

    hash_box = (LEFT, 215, W - RIGHT, 550)
    temp_box = (LEFT, 640, W - RIGHT, 810)

    def x_of(h):
        return hash_box[0] + (hash_box[2] - hash_box[0]) * h / hours

    def y_in(box, v, top):
        return box[3] - (box[3] - box[1]) * v / top

    svg = [
        (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" '
            f'viewBox="0 0 {W} {H}" '
            'font-family="-apple-system, Helvetica, Arial, sans-serif">'
        ),
        f'<rect width="{W}" height="{H}" fill="{BG}"/>',
        (
            f'<text x="{LEFT}" y="62" fill="{TEXT}" font-size="34" font-weight="600">'
            f"{escape(a.title)}</text>"
        ),
    ]

    # Panels, grid and axes.
    step = nice_step(hours, 8)
    for box, top, unit, ticks in (
        (hash_box, ths_top, "TH/s", range(0, ths_top + 1, 2 if ths_top <= 20 else 5)),
        (temp_box, t_top, "°C", range(0, t_top + 1, 20)),
    ):
        x0, y0, x1, y1 = box
        svg.append(
            f'<rect x="{x0}" y="{y0}" width="{x1 - x0}" height="{y1 - y0}" '
            f'fill="{PANEL}" rx="6"/>'
        )
        for v in ticks:
            y = y_in(box, v, top)
            svg.append(
                f'<line x1="{x0}" y1="{y:.1f}" x2="{x1}" y2="{y:.1f}" stroke="{GRID}"/>'
            )
            svg.append(
                f'<text x="{x0 - 14}" y="{y + 6:.1f}" fill="{MUTED}" font-size="18" '
                f'text-anchor="end">{v}</text>'
            )
        svg.append(
            f'<text x="{x1}" y="{y0 - 12}" fill="{MUTED}" font-size="18" '
            f'text-anchor="end">{unit}</text>'
        )
        h = 0.0
        while h <= hours + 1e-9:
            x = x_of(h)
            svg.append(
                f'<line x1="{x:.1f}" y1="{y0}" x2="{x:.1f}" y2="{y1}" stroke="{GRID}" '
                f'stroke-dasharray="2 6"/>'
            )
            h += step
    h = 0.0
    while h <= hours + 1e-9:
        label = f"{h:g} h" if hours >= 1.5 else f"{h * 60:g} min"
        svg.append(
            f'<text x="{x_of(h):.1f}" y="{temp_box[3] + 30}" fill="{MUTED}" '
            f'font-size="18" text-anchor="middle">{label}</text>'
        )
        h += step
    svg.append(
        f'<text x="{hash_box[0]}" y="{hash_box[1] - 12}" fill="{TEXT}" '
        f'font-size="20">Hashrate</text>'
    )
    svg.append(
        f'<text x="{temp_box[0]}" y="{temp_box[1] - 12}" fill="{TEXT}" '
        f'font-size="20">Hottest chip in the machine</text>'
    )

    # Lines, and the figures for the legend.
    legend = []
    settled_at = 0
    shade_at = len(svg)
    for n, run in enumerate(runs):
        colour, light = COLOURS.get(run["fw"], ["#3fb950", "#7ee787"])
        rows = run["rows"]
        hrs = [(r["t"] - run["t0"]) / 3600 for r in rows]
        raw = [r.get("ths") if r.get("fw") else None for r in rows]
        avg = smooth(raw, a.smooth or max(5, len(rows) // 150))
        svg += polyline(
            [
                None if v is None else (x_of(h), y_in(hash_box, v, ths_top))
                for h, v in zip(hrs, raw)
            ],
            light + "55",
            1,
        )
        svg += polyline(
            [
                None if v is None else (x_of(h), y_in(hash_box, v, ths_top))
                for h, v in zip(hrs, avg)
            ],
            colour,
            3.5,
        )
        hot = []
        for h, r in zip(hrs, rows):
            ts = [
                c.get("chip")
                for c in (r.get("chains") or {}).values()
                if isinstance(c.get("chip"), (int, float))
            ]
            hot.append(
                (x_of(h), y_in(temp_box, max(ts), t_top))
                if ts and r.get("fw")
                else None
            )
        svg += polyline(hot, colour, 2.5)
        run["mean"] = None

        answered = [v for v in raw if v is not None]
        span = (rows[-1]["t"] - rows[0]["t"]) / 3600
        # Mujina's estimate overshoots in its first minutes (18 to 21 TH/s
        # on a 14 TH/s S9i), so the average leaves the start of each run
        # out, when the run is long enough to spare it.
        settle_h = a.settle / 60 if span >= 2 * a.settle / 60 else 0
        steady = [v for h, v in zip(hrs, raw) if v is not None and h >= settle_h]
        mean = sum(steady) / len(steady) if steady else 0
        up = 100 * len(answered) / len(rows)
        if settle_h and not settled_at:
            x0 = x_of(0)
            svg.insert(
                shade_at,
                f'<rect x="{x0:.1f}" y="{hash_box[1]}" width="{x_of(settle_h) - x0:.1f}" '
                f'height="{hash_box[3] - hash_box[1]}" fill="{TEXT}" fill-opacity="0.035"/>',
            )
            settled_at = settle_h
        hottest = max(
            (
                c.get("chip")
                for r in rows
                for c in (r.get("chains") or {}).values()
                if isinstance(c.get("chip"), (int, float))
            ),
            default=None,
        )
        shares = [r.get("shares") for r in rows if isinstance(r.get("shares"), int)]
        name = run["label"] or {"mujina": "Mujina", "stock": "Stock firmware"}.get(
            run["fw"], run["fw"]
        )
        host = rows[0].get("host", "")
        average = f"{mean:.2f} TH/s average"
        if settle_h:
            average += f" after the first {a.settle:g} min"
        facts = [
            average,
            f"{span:.1f} h" if span >= 1 else f"{span * 60:.0f} min",
        ]
        facts.append(f"answered {up:.1f}% of samples")
        if hottest is not None:
            facts.append(f"hottest chip {hottest:.0f} °C")
        if len(shares) > 1:
            facts.append(f"{shares[-1] - shares[0]} shares")
        run["mean"] = mean
        legend.append((colour, name, host, " · ".join(facts)))

    if settled_at:
        svg.append(
            f'<text x="{x_of(settled_at / 2):.1f}" y="{hash_box[3] - 14}" fill="{MUTED}" '
            f'font-size="15" text-anchor="middle">settling</text>'
        )

    y = 112
    for colour, name, host, facts in legend:
        svg.append(
            f'<rect x="{LEFT}" y="{y - 14}" width="26" height="6" rx="3" fill="{colour}"/>'
        )
        svg.append(
            f'<text x="{LEFT + 36}" y="{y - 6}" fill="{TEXT}" font-size="20" font-weight="600">'
            f"{escape(name)}"
            f'<tspan fill="{MUTED}" font-weight="400">  {escape(host)}  ·  {escape(facts)}</tspan></text>'
        )
        y += 32

    # With one stock run and one mujina run, say how far apart they are.
    by_fw = {}
    for run in runs:
        by_fw.setdefault(run["fw"], []).append(run["mean"])
    if len(by_fw.get("stock", [])) == 1 and len(by_fw.get("mujina", [])) == 1:
        stock_mean, mujina_mean = by_fw["stock"][0], by_fw["mujina"][0]
        if stock_mean:
            pct = 100 * (mujina_mean - stock_mean) / stock_mean
            svg.append(
                f'<text x="{W - RIGHT}" y="62" fill="{COLOURS["mujina"][0]}" font-size="34" '
                f'font-weight="600" text-anchor="end">{pct:+.1f}% hashrate</text>'
            )

    svg.append(
        f'<text x="{W - RIGHT}" y="{H - 24}" fill="{MUTED}" font-size="16" text-anchor="end">'
        f"Sampled from each miner's own API by scripts/s9/sample.py</text>"
    )
    svg.append("</svg>")
    with open(a.out, "w") as f:
        f.write("\n".join(svg) + "\n")
    print(f"wrote {os.path.abspath(a.out)}")


if __name__ == "__main__":
    main()
