#!/usr/bin/env python3
"""Record an S9's hashrate, temperatures and fans once a minute.

    scripts/s9/sample.py MINER [--every SECONDS] [--hours H] [--out FILE]

Each sample is one JSON line. While mujina-minerd runs with its API
open on the network (MUJINA_API_LISTEN=0.0.0.0), the sample comes from
its API on port 7785. Otherwise it comes from the stock miner's
cgminer-style API on port 4028, so a stock baseline and a mujina run
are recorded the same way. When neither answers, the line says so, so
gaps show up in the chart as gaps rather than being smoothed over.

chart.py turns one or more of these files into a picture.

Only the Python standard library is used.
"""

import argparse
import json
import socket
import sys
import time
import urllib.request

MUJINA_PORT = 7785
STOCK_PORT = 4028


def mujina(host):
    url = f"http://{host}:{MUJINA_PORT}/api/v0/miner"
    with urllib.request.urlopen(url, timeout=5) as r:
        m = json.load(r)
    chains = {}
    fans = []
    for board in m.get("boards", []):
        for t in board.get("temperatures", []):
            chain, _, kind = t["name"].partition("-")
            chains.setdefault(chain.removeprefix("chain"), {})[kind] = t.get(
                "temperature_c"
            )
        for p in board.get("powers", []):
            chains.setdefault(p["name"].removeprefix("chain"), {})["volts"] = p.get(
                "voltage_v"
            )
        for th in board.get("threads", []):
            # Threads are named "S9 chain 6" and so on.
            index = th["name"].split()[-1]
            if index.isdigit():
                chains.setdefault(index, {})["ths"] = th.get("hashrate", 0) / 1e12
        fans += [f.get("rpm") for f in board.get("fans", [])]
    return {
        "fw": "mujina",
        "ths": m.get("hashrate", 0) / 1e12,
        "shares": m.get("shares_submitted"),
        "uptime_s": m.get("uptime_secs"),
        "chains": chains,
        "fans": fans,
    }


def cgminer(host, command):
    with socket.create_connection((host, STOCK_PORT), timeout=5) as s:
        s.sendall(json.dumps({"command": command}).encode())
        data = b""
        while chunk := s.recv(65536):
            data += chunk
    return json.loads(data.rstrip(b"\0").decode(errors="replace"))


def stock(host):
    summary = cgminer(host, "summary")["SUMMARY"][0]
    mhs = summary.get("MHS 1m", summary.get("MHS 5s", 0))
    chains = {}
    try:
        for t in cgminer(host, "temps").get("TEMPS", []):
            chains[str(t["ID"])] = {"chip": t.get("Chip"), "board": t.get("Board")}
    except (OSError, ValueError, KeyError):
        pass
    try:
        fans = [f.get("RPM") for f in cgminer(host, "fans").get("FANS", [])]
    except (OSError, ValueError, KeyError):
        fans = []
    return {
        "fw": "stock",
        "ths": mhs / 1e6,
        "shares": summary.get("Accepted"),
        "uptime_s": summary.get("Elapsed"),
        "chains": chains,
        "fans": fans,
    }


def sample(host):
    errors = []
    for source in (mujina, stock):
        try:
            return source(host)
        except (OSError, ValueError, KeyError, IndexError) as e:
            errors.append(f"{source.__name__}: {e}")
    return {"fw": None, "error": "; ".join(errors)}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("host")
    ap.add_argument("--every", type=float, default=60)
    ap.add_argument("--hours", type=float, help="stop after this long")
    ap.add_argument("--out", help="default: samples-HOST.jsonl")
    a = ap.parse_args()
    out = a.out or f"samples-{a.host}.jsonl"
    stop = time.time() + a.hours * 3600 if a.hours else None
    with open(out, "a", buffering=1) as f:
        while stop is None or time.time() < stop:
            started = time.time()
            s = {"t": round(started), "host": a.host, **sample(a.host)}
            f.write(json.dumps(s) + "\n")
            if s["fw"]:
                print(f"{time.strftime('%H:%M:%S')} {s['fw']:6} {s['ths']:6.2f} TH/s")
            else:
                print(f"{time.strftime('%H:%M:%S')} no answer", file=sys.stderr)
            time.sleep(max(0, a.every - (time.time() - started)))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
