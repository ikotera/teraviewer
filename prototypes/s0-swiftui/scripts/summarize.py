#!/usr/bin/env python3
"""measure.jsonl・preview.jsonl を集計して、モードごとの中央値を results/summary.json に書き、表を標準出力に出す。"""
import json
import os
import re
import statistics
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MB = 2 ** 20


def med(xs):
    xs = [x for x in xs if x is not None]
    return round(statistics.median(xs), 2) if xs else None


def rng(xs):
    xs = [x for x in xs if x is not None]
    return (round(min(xs), 1), round(max(xs), 1)) if xs else None


def load1(s):
    m = re.search(r"load averages?: ([\d.]+)", s or "")
    return float(m.group(1)) if m else None


def short(name):
    return {"com.apple.WebKit.WebContent": "WebContent", "com.apple.WebKit.GPU": "WebKit.GPU",
            "com.apple.WebKit.Networking": "WebKit.Networking", "com.apple.audio.SandboxHelper": "audio.SandboxHelper"}.get(name, name)


def main():
    rows = [json.loads(l) for l in open(os.path.join(ROOT, "results/raw/measure.jsonl"))]
    out: dict = {}
    for mode in dict.fromkeys(r["mode"] for r in rows):
        rs = [r for r in rows if r["mode"] == mode]
        d: dict = {"runs": len(rs)}
        d["first_frame_ms_med"] = med([r.get("first_frame_ms") for r in rs])
        d["first_frame_ms_range"] = rng([r.get("first_frame_ms") for r in rs])
        d["first_draw_ms_med"] = med([r.get("first_draw_ms") for r in rs])
        d["open_s_med"] = med([r.get("open_s") for r in rs])
        for key in ("fp_idle", "fp_after_flip"):
            if not all(key in r for r in rs):
                continue
            tot = [sum(v["footprint"] for v in r[key].values()) / MB for r in rs]
            d[f"{key}_total_mb_med"] = med(tot)
            d[f"{key}_total_mb_range"] = rng(tot)
            names = sorted({v["name"] for r in rs for v in r[key].values()})
            d[f"{key}_by_process_mb_med"] = {
                short(n): med([sum(v["footprint"] for v in r[key].values() if v["name"] == n) / MB for r in rs]) for n in names}
        # 無操作時 10 秒の CPU（本体＋責任者の子プロセス）
        tot_cpu, main_cpu = [], []
        for r in rs:
            c = r.get("idle_cpu_s", {})
            vals = [v for v in c.values() if v is not None]
            tot_cpu.append(sum(vals) if vals else None)
            mp = next((k for k, v in r.get("fp_idle", {}).items() if v["name"] == "S0SwiftUI"), None)
            main_cpu.append(c.get(mp) if mp else None)
        d["idle_cpu_10s_total_med"] = med(tot_cpu)
        d["idle_cpu_10s_total_range"] = rng(tot_cpu)
        d["idle_cpu_10s_main_med"] = med(main_cpu)
        d["vmmap_main_peak_mb_med"] = med([r.get("vmmap_main_peak_mb") for r in rs])
        if all("flip" in r for r in rs):
            for k in ("work_med", "work_p95", "work_max", "frame_med", "frame_p95", "frame_max", "hits", "n"):
                d[f"flip_{k}_med"] = med([r["flip"].get(k) for r in rs])
            d["flip_frame_max_all"] = max(r["flip"]["frame_max"] for r in rs)
        loads = [load1(r.get("uptime_start")) for r in rs] + [load1(r.get("uptime_idle")) for r in rs]
        d["load1_range"] = rng(loads)
        d["load1_med"] = med(loads)
        d["helpers"] = sorted({short(v) for r in rs for v in r.get("helpers", {}).values()})
        d["helpers_left_after_quit"] = sum(len(r.get("helpers_left", [])) for r in rs)
        out[mode] = d
    pv = os.path.join(ROOT, "results/raw/preview.jsonl")
    if os.path.exists(pv):
        prow = [json.loads(l) for l in open(pv)]
        pd: dict = {}
        for kind in dict.fromkeys(r["kind"] for r in prow):
            rs = [r for r in prow if r["kind"] == kind]
            tot = [sum(v["footprint"] for v in r["fp"].values()) / MB for r in rs]
            main = [sum(v["footprint"] for v in r["fp"].values() if v["name"] == "Preview") / MB for r in rs]
            pd[kind] = {"runs": len(rs), "total_mb_med": med(tot), "total_mb_range": rng(tot), "preview_mb_med": med(main),
                        "processes": sorted({v["name"] for r in rs for v in r["fp"].values()}),
                        "load1_range": rng([load1(r.get("uptime")) for r in rs])}
        out["preview_app"] = pd
    os.makedirs(os.path.join(ROOT, "results"), exist_ok=True)
    with open(os.path.join(ROOT, "results/summary.json"), "w") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
    json.dump(out, sys.stdout, ensure_ascii=False, indent=1)


if __name__ == "__main__":
    main()
