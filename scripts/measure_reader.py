#!/usr/bin/env python3
"""読書の窓の計測（S6。PLAN §11。docs/steps/S6.md）。合成のキー・マウスの操作は送らない。

使い方（リポジトリの直下で）:
  python3 -I scripts/measure_reader.py --app dist/teraviewer.app --data <スクラッチのデータの場所> --open 0 \\
      --runs 3 --flips 400 --interval 150 --out <結果.json> [--layout single|spread] [--wire rgba|bmp|png|jpeg] [--env 名前=値] [--label x]

1 回の手順:
  1. `open -n -g -F` で起動し（WebKit の子プロセスをアプリの子として数えるため。scripts/measure_app.py と同じ）、
     ライブラリの窓が TERAVIEWER_OPEN の本を開く。最初に出すページは TERAVIEWER_PAGE=0
  2. 「本を開く」（reader_open_start）から「最初のページを描いた」（reader_first_page）までの時間
  3. 3 秒後（--idle-wait）のメモリ（phys_footprint。本体＋WebKit の子プロセス）と、10 秒間の無操作の CPU
  4. アプリ内のタイマーで --flips 回めくる（TERAVIEWER_AUTOFLIP）。その間 0.25 秒ごとにメモリを取り、最大値を出す
  5. 画面が報告する autoflip_done（取りこぼし・めくりの時間）を読む
画面がロック中は rAF が来ないので、めくりの時間は「めくりの処理から DOM の差し替え（canvas への描画）まで」
（dom）で、表示のフレームまで（paint）は取れない。どちらの値かは結果の visibility で分かる。
"""
import argparse
import json
import os
import re
import signal
import statistics
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from measure_app import alive, cpu_total, load_avg, mem_snapshot, webkit_children  # noqa: E402


def breakdown(pid: int, logdir: Path, tag: str) -> dict:
    """本体と WebKit の子プロセス（WebContent・GPU）の phys_footprint の内訳（`footprint -p`。上位の分類を MB で）。
    生の出力は logdir に残す"""
    out: dict = {"t": round(time.time(), 2)}
    for kpid, name in [(pid, "app"), *webkit_children(pid).items()]:
        if name not in ("app", "WebContent", "GPU"):
            continue
        try:
            txt = subprocess.run(["footprint", *(["-v"] if os.environ.get("TV_FOOTPRINT_VERBOSE") else []), "-p", str(kpid)], capture_output=True, text=True, timeout=20).stdout
        except subprocess.TimeoutExpired:
            out[f"{name}:{kpid}"] = "timeout"
            continue
        (logdir / f"{tag}.footprint-{name}-{kpid}-{int(time.time())}.txt").write_text(txt)
        cats = {}
        for line in txt.splitlines():
            m = re.match(r"^\s*([\d.]+)\s+(KB|MB|GB|B)\s+[\d.]+\s+(?:KB|MB|GB|B)\s+[\d.]+\s+(?:KB|MB|GB|B)\s+\d+\s+(.+?)\s*$", line)
            if not m:
                continue
            v = float(m.group(1)) * {"B": 1 / 1048576, "KB": 1 / 1024, "MB": 1, "GB": 1024}[m.group(2)]
            if v >= 2:
                cats[m.group(3)] = round(v, 1)
        tot = re.search(r"Footprint:\s*([\d.]+)\s*(KB|MB|GB)", txt)
        out[f"{name}:{kpid}"] = {"footprint": tot.group(0) if tot else None, "cats": cats}
    return out


def run_once(a, logdir: Path, tag: str) -> dict:
    app = Path(a.app).resolve()
    binary = str(app / "Contents/MacOS/teraviewer")
    errf = logdir / f"{tag}.stderr.log"
    errf.write_text("")
    before = set(int(x) for x in subprocess.run(["pgrep", "-f", binary], capture_output=True, text=True).stdout.split())
    envs = {
        "TERAVIEWER_DATA_DIR": a.data,
        "TERAVIEWER_BACKGROUND": "1",
        "TERAVIEWER_NO_SCAN": "1",
        "TERAVIEWER_OPEN": str(a.open),
        "TERAVIEWER_PAGE": "0",
        "TERAVIEWER_WIN_W": str(a.width),
        "TERAVIEWER_WIN_H": str(a.height),
        "TERAVIEWER_THEME": "light",
        "TERAVIEWER_AUTOFLIP": str(a.flips),
        "TERAVIEWER_AUTOFLIP_INTERVAL_MS": str(a.interval),
        "TERAVIEWER_AUTOFLIP_DELAY_MS": str(a.delay),
        "TERAVIEWER_MEASURE": f"{time.time() * 1000:.1f}",
    }
    if a.layout:
        envs["TERAVIEWER_LAYOUT"] = a.layout
    if a.wire:
        envs["TERAVIEWER_WIRE"] = a.wire
    for kv in a.env:
        k, v = kv.split("=", 1)
        envs["TERAVIEWER_" + k] = v
    rec: dict = {"load_before": load_avg()}
    cmd = ["open", "-n", "-g", "-F", "--stderr", str(errf)]
    for k, v in envs.items():
        cmd += ["--env", f"{k}={v}"]
    subprocess.run(cmd + [str(app)], check=True)
    pid = None
    t = time.time()
    while time.time() - t < 30 and pid is None:
        cand = [int(x) for x in subprocess.run(["pgrep", "-f", binary], capture_output=True, text=True).stdout.split()
                if int(x) not in before]
        pid = max(cand) if cand else None
        time.sleep(0.05)
    if pid is None:
        return {"error": "no pid"}

    def lines():
        return errf.read_text(errors="ignore").splitlines()

    def wait_for(pat: str, timeout: float) -> bool:
        t = time.time()
        while time.time() - t < timeout:
            if any(pat in l for l in lines()):
                return True
            time.sleep(0.1)
        return False

    kids = {}
    peak = 0.0
    try:
        if not wait_for("reader_first_page", 60):
            rec["error"] = "first page timeout"
            return rec
        time.sleep(a.idle_wait)
        rec["mem_idle"] = mem_snapshot(pid)
        kids.update(webkit_children(pid))
        procs = [pid] + list(kids)
        if a.cpu_idle_seconds:
            c0 = cpu_total(procs)
            time.sleep(a.cpu_idle_seconds)
            rec["cpu_idle_s"] = round(cpu_total(procs) - c0, 3)
        if a.flips:
            if not wait_for("autoflip_start", a.delay / 1000 + 30):
                rec["error"] = "autoflip did not start"
            else:
                c0 = cpu_total(procs)
                t0 = time.time()
                deadline = t0 + a.flips * (a.interval / 1000) + 90
                peaks = {}
                # 内訳（v0.12.1）: めくりの途中（予定の時間の割合 --breakdown）で WebKit の子プロセスの `footprint` を取る
                bd_at = [t0 + f * a.flips * (a.interval / 1000) for f in a.breakdown]
                while time.time() < deadline and not any("autoflip_done" in l for l in lines()):
                    if bd_at and time.time() >= bd_at[0]:
                        bd_at.pop(0)
                        rec.setdefault("breakdown", []).append(breakdown(pid, logdir, tag))
                    snap = mem_snapshot(pid)
                    if snap["total"] > peak:
                        peak = snap["total"]
                        rec["mem_peak_snapshot"] = snap
                    for k, v in snap.items():
                        peaks[k] = max(peaks.get(k, 0), v or 0)
                    time.sleep(0.25)
                rec["mem_peak_by_process"] = peaks
                rec["cpu_flip_s"] = round(cpu_total(procs) - c0, 3)
                rec["flip_wall_s"] = round(time.time() - t0, 2)
                rec["mem_peak_total"] = peak
                time.sleep(1)
                rec["mem_after"] = mem_snapshot(pid)
                time.sleep(4)
                rec["mem_after5"] = mem_snapshot(pid)
        rec["load_after"] = load_avg()
    finally:
        kids.update(webkit_children(pid))
        os.kill(pid, signal.SIGTERM)
        t = time.time()
        while alive(pid) and time.time() - t < 10:
            time.sleep(0.1)
        if alive(pid):
            os.kill(pid, signal.SIGKILL)
        time.sleep(1.5)
        rec["webkit_left_after_exit"] = [k for k in kids if alive(k)]
    ls = lines()
    times = {}
    for l in ls:
        m = re.search(r"TV_MEASURE (\w+).*t_ms=([\d.]+)", l)
        if m and m.group(1) not in times:
            times[m.group(1)] = float(m.group(2))
        if "autoflip_done" in l:
            rec["autoflip"] = json.loads(l.split("autoflip_done", 1)[1].rsplit(" t_ms=", 1)[0])
        if "reader_first_page" in l:
            rec["first_page_line"] = l
        if "js_error" in l:
            rec.setdefault("js_errors", []).append(l)
    if "reader_open_start" in times and "reader_first_page" in times:
        rec["open_to_first_page_ms"] = round(times["reader_first_page"] - times["reader_open_start"], 1)
    rec["times"] = times
    return rec


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", required=True)
    ap.add_argument("--data", required=True)
    ap.add_argument("--open", type=int, default=0)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--flips", type=int, default=400)
    ap.add_argument("--interval", type=int, default=150)
    ap.add_argument("--delay", type=int, default=15000)
    ap.add_argument("--layout", default=None)
    ap.add_argument("--wire", default=None)
    ap.add_argument("--width", type=int, default=1100)
    ap.add_argument("--height", type=int, default=800)
    ap.add_argument("--env", action="append", default=[], help="TERAVIEWER_ を除いた名前=値（例 PAGE_WORKERS=1）")
    ap.add_argument("--idle-wait", type=float, default=3.0,
                    help="最初のページから無操作の CPU を測り始めるまでの秒（S7: 開いた直後の一度きりの処理を除いて測るとき 15）")
    ap.add_argument("--cpu-idle-seconds", type=int, choices=(0, 10), default=10,
                    help="無操作の CPU の測定秒数。スクロールだけを比べるときは 0 で省略")
    ap.add_argument("--breakdown", type=float, action="append", default=[],
                    help="めくりの予定の時間のこの割合（0〜1）で WebKit の子の `footprint` の内訳を取る（v0.12.1。複数可）")
    ap.add_argument("--label", default="")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    res = []
    for i in range(a.runs):
        r = run_once(a, out.parent, f"{a.label}-{i}-{int(time.time())}")
        r["run"] = i
        res.append(r)
        af = r.get("autoflip", {})
        print(json.dumps({
            "run": i, "open_to_first_page_ms": r.get("open_to_first_page_ms"),
            "mem_idle": r.get("mem_idle", {}).get("total"), "cpu_idle_s": r.get("cpu_idle_s"),
            "mem_peak": r.get("mem_peak_total"), "mem_after": r.get("mem_after", {}).get("total"),
            "flips_ok": af.get("ok"), "received": af.get("received"), "hits": af.get("hits"), "misses": af.get("misses"),
            "dom": af.get("dom"), "paint": af.get("paint"), "fetch": af.get("fetch"), "decode": af.get("decode"),
            "render": af.get("render"), "visibility": af.get("visibility"), "error": r.get("error"),
            "js_errors": r.get("js_errors"), "load": [r.get("load_before"), r.get("load_after")],
            "gfx": af.get("gfx"), "peak_by_process": r.get("mem_peak_by_process"), "breakdown": r.get("breakdown"),
        }, ensure_ascii=False), flush=True)
        time.sleep(2)
    out.write_text(json.dumps(res, ensure_ascii=False, indent=1))
    ok = [r for r in res if "error" not in r]

    def med(xs):
        xs = [x for x in xs if x is not None]
        return statistics.median(xs) if xs else None

    print("SUMMARY", json.dumps({
        "label": a.label, "runs_ok": len(ok),
        "open_to_first_page_ms": med([r.get("open_to_first_page_ms") for r in ok]),
        "mem_idle_mb": med([r.get("mem_idle", {}).get("total") for r in ok]),
        "cpu_idle_s": med([r.get("cpu_idle_s") for r in ok]),
        "mem_peak_mb_max": max([r.get("mem_peak_total") or 0 for r in ok], default=None),
        "mem_after_mb": med([r.get("mem_after", {}).get("total") for r in ok]),
    }, ensure_ascii=False))


if __name__ == "__main__":
    main()
