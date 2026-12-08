#!/usr/bin/env python3
"""measure.py の結果（JSON）を画面ごとに集計し、Markdown の表にする（中央値・最小・最大）。

使い方: python3 -I scripts/summarize.py measure/raw/result.json [measure/raw/result2.json ...]
"""
import json
import re
import statistics
import sys
from collections import defaultdict

rows = [r for f in sys.argv[1:] for r in json.load(open(f))]
by = defaultdict(list)
for r in rows:
    if "error" in r:
        print("error:", r["screen"], r["run"], r["error"])
        continue
    by[r["screen"]].append(r)


def med(xs, nd=1):
    xs = [x for x in xs if x is not None]
    return (round(statistics.median(xs), nd), round(min(xs), nd), round(max(xs), nd), len(xs)) if xs else None


def fmt(t):
    return "―" if t is None else f"{t[0]}（{t[1]}〜{t[2]}、n={t[3]}）"


def kinds(snap):
    """プロセスの種類ごとの footprint（MB）"""
    out = defaultdict(float)
    for k, v in snap.items():
        if isinstance(v, dict):
            out[k.split(":")[0]] += v["cur"] or 0
    return out


order = ["empty", "epub", "jpeg", "heic", "jpeg-bitmap", "heic-bitmap", "jpeg-worker", "heic-worker", "pdf", "pdfjs"]
print("| 画面 | 初回描画 ms | メモリ 表示直後 MB（合計） | 内訳（app / WebContent / GPU / Networking、中央値） | めくり後 MB | 無操作 10 秒の CPU 秒（合計） | 負荷（1 分平均の範囲） |")
print("|---|---|---|---|---|---|---|")
for s in order:
    rs = by.get(s)
    if not rs:
        continue
    fp = med([r.get("first_paint_ms") for r in rs])
    mi = med([r["mem_idle"]["total_cur"] for r in rs])
    mf = med([r["mem_after_flip"]["total_cur"] for r in rs if "mem_after_flip" in r])
    cpu = med([r["cpu_idle_total_s"] for r in rs], 2)
    ks = defaultdict(list)
    for r in rs:
        for k, v in kinds(r["mem_idle"]).items():
            ks[k].append(v)
    inner = " / ".join(f"{round(statistics.median(ks[k]), 1) if ks.get(k) else '―'}" for k in ("app", "WebContent", "GPU", "Networking"))
    loads = [float(r["load_before"].split()[0]) for r in rs]
    print(f"| {s} | {fmt(fp)} | {fmt(mi)} | {inner} | {fmt(mf)} | {fmt(cpu)} | {min(loads)}〜{max(loads)} |")

print()
print("| 画面 | めくりのフレームの描画完了 ms（中央値の中央値 / p95 の最大 / 最大） | 16.7 ms 超の回数 | 次の rAF まで ms（中央値の中央値 / p95 の最大） | rAF の間隔 ms（中央値） | 25 ms 超の間隔 | 先読みの取りこぼし |")
print("|---|---|---|---|---|---|---|")
for s in order[1:]:
    rs = by.get(s)
    if not rs:
        continue
    pm, pp, pmax, iv, over, iover, miss = [], [], [], [], 0, 0, 0
    nm, np_ = [], []
    n = 0
    for r in rs:
        a = r.get("autoflip", "")
        p = json.loads(re.search(r"paint=(\{[^}]*\})", a).group(1))
        i = json.loads(re.search(r"interval=(\{[^}]*\})", a).group(1))
        nx = json.loads(re.search(r"next=(\{[^}]*\})", a).group(1))
        nm.append(nx["med"]); np_.append(nx["p95"])
        pm.append(p["med"]); pp.append(p["p95"]); pmax.append(p["max"]); iv.append(i["med"])
        over += int(re.search(r"paint_over16=(\d+)", a).group(1))
        iover += int(re.search(r"interval_over25=(\d+)", a).group(1))
        miss += int(re.search(r"miss=(\d+)", a).group(1))
        n += int(re.search(r" n=(\d+)", a).group(1))
    print(f"| {s} | {statistics.median(pm)} / {max(pp)} / {max(pmax)} | {over}/{n} | {statistics.median(nm)} / {max(np_)} | {statistics.median(iv)} | {iover}/{n} | {miss}/{n} |")

print()
print("| 画面 | ピーク合計 MB（中央値 / 最大） | WebContent のピーク MB（中央値 / 最大） |")
print("|---|---|---|")
for s in order:
    rs = by.get(s)
    if not rs:
        continue
    snaps = [r.get("mem_after_flip") or r["mem_idle"] for r in rs]
    tp = [x["total_peak"] for x in snaps]
    wp = [v["peak"] for x in snaps for k, v in x.items() if isinstance(v, dict) and k.startswith("WebContent")]
    print(f"| {s} | {statistics.median(tp)} / {max(tp)} | {statistics.median(wp)} / {max(wp)} |")

print()
for s in order:
    rs = by.get(s)
    if not rs:
        continue
    keys = ["rust_main_ms", "dom_ready_ms", "content_ready_ms", "first_paint_ms"]
    print(s, {k: fmt(med([r.get(k) for r in rs])) for k in keys})
    cpu_parts = defaultdict(list)
    for r in rs:
        for k, v in r["cpu_idle_s"].items():
            cpu_parts[k].append(v)
    print("  cpu parts", {k: fmt(med(v, 2)) for k, v in cpu_parts.items()})
    print("  webkit_left_after_exit", [r.get("webkit_left_after_exit") for r in rs])
