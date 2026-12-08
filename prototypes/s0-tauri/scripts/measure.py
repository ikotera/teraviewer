#!/usr/bin/env python3
"""S0（Tauri）の計測。リリースビルドの .app の実行ファイルを、画面ごとに N 回起動して測る。

使い方（prototypes/s0-tauri で）:
  python3 -I scripts/measure.py --bin <.app/Contents/MacOS/実行ファイルの絶対パス> --runs 5 --out measure/raw/result.json

1 回の手順:
  1. `uptime` の負荷を記録し、起動直前の時刻を TERAVIEWER_MEASURE で渡して `open -n -g` で起動する
     （LaunchServices 経由。前面に出さない。直接 exec すると WebKit の子プロセスがアプリの子として数えられない）
  2. 最初の描画の行（TV_MEASURE first_paint_ms=...）を待つ
  3. 3 秒待ってメモリ（footprint の phys_footprint。本体＋WebKit の子プロセス）
  4. 10 秒間の CPU 時間の増分（ps -o time=。本体＋WebKit の子プロセス）
  5. 画面が自動めくり（アプリ内のタイマー）を終えるのを待ち、もう一度メモリ
  6. 終了させ、WebKit の子プロセスも消えたことを確かめる
合成のキー・マウスイベントは送らない。
"""
import argparse
import ctypes
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

_lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
_resp = _lib.responsibility_get_pid_responsible_for_pid
_resp.restype = ctypes.c_int
_resp.argtypes = [ctypes.c_int]


def webkit_children(app_pid: int) -> dict:
    """app_pid が責任を持つ WebKit の XPC プロセス（WebContent・GPU・Networking）"""
    out = subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True).stdout
    res = {}
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2 or "com.apple.WebKit" not in parts[1]:
            continue
        pid = int(parts[0])
        if _resp(pid) == app_pid:
            res[pid] = parts[1].rsplit("/", 1)[-1].replace("com.apple.WebKit.", "")
    return res


def footprint(pid: int) -> dict:
    out = subprocess.run(["footprint", "-f", "bytes", "--noCategories", "-p", str(pid)],
                         capture_output=True, text=True).stdout
    cur = re.search(r"phys_footprint:\s+(\d+)", out)
    peak = re.search(r"phys_footprint_peak:\s+(\d+)", out)
    mb = lambda m: round(int(m.group(1)) / 1024 / 1024, 1) if m else None
    return {"cur": mb(cur), "peak": mb(peak)}


def cpu_seconds(pid: int):
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return None
    # [[dd-]hh:]mm:ss.cc
    parts = out.replace("-", ":").split(":")
    secs = 0.0
    for p in parts:
        secs = secs * 60 + float(p)
    return secs


def mem_snapshot(app_pid: int) -> dict:
    procs = {app_pid: "app"}
    procs.update(webkit_children(app_pid))
    snap = {}
    for pid, name in procs.items():
        snap[f"{name}:{pid}"] = footprint(pid)
    snap["total_cur"] = round(sum(v["cur"] or 0 for k, v in snap.items()), 1)
    snap["total_peak"] = round(sum(v["peak"] or 0 for k, v in snap.items() if isinstance(v, dict)), 1)
    return snap


def load_avg() -> str:
    return subprocess.run(["uptime"], capture_output=True, text=True).stdout.strip().split("load averages:")[-1].strip()


def find_app_pid(binary: str, not_in: set, timeout: float = 30):
    t = time.time()
    while time.time() - t < timeout:
        out = subprocess.run(["pgrep", "-f", binary], capture_output=True, text=True).stdout.split()
        cand = [int(x) for x in out if int(x) not in not_in]
        if cand:
            return max(cand)
        time.sleep(0.05)
    return None


def alive(pid: int) -> bool:
    return subprocess.run(["ps", "-p", str(pid)], capture_output=True).returncode == 0


def run_once(binary: str, screen: str, autoflip: int, idle_s: float, logdir: Path, tag: str) -> dict:
    """LaunchServices（open）で起動する。直接 exec すると WebKit の子プロセスの「責任プロセス」が
    起動した側（端末など）になり、アプリの子として数えられないため。-g で前面に出さない"""
    app = str(Path(binary).parents[2])
    envs = {
        "TERAVIEWER_SCREEN": screen,
        "TERAVIEWER_AUTOFLIP": str(autoflip),
        # 自動めくりは、無操作の CPU の計測（最初の描画＋3 秒＋10 秒）が終わってから始める
        "TERAVIEWER_AUTOFLIP_DELAY_MS": "17000",
        "TERAVIEWER_FLIP_INTERVAL_MS": "300",
    }
    rec = {"screen": screen, "load_before": load_avg()}
    errf = logdir / f"{tag}.stderr.log"
    errf.write_text("")
    before = set(int(x) for x in subprocess.run(["pgrep", "-f", binary], capture_output=True, text=True).stdout.split())
    envs["TERAVIEWER_MEASURE"] = f"{time.time() * 1000:.1f}"
    cmd = ["open", "-n", "-g", "-F", "--stderr", str(errf)]
    for k, v in envs.items():
        cmd += ["--env", f"{k}={v}"]
    subprocess.run(cmd + [app], check=True)
    pid = find_app_pid(binary, before)
    if pid is None:
        rec["error"] = "no pid"
        return rec

    def lines():
        return errf.read_text(errors="ignore").splitlines()

    def wait_for(pat: str, timeout: float) -> bool:
        t = time.time()
        while time.time() - t < timeout:
            if any(pat in l for l in lines()):
                return True
            time.sleep(0.1)
        return False

    kids_seen = {}
    try:
        if not wait_for("first_paint_ms=", 60):
            rec["error"] = "first paint timeout"
            return rec
        time.sleep(3)
        rec["mem_idle"] = mem_snapshot(pid)
        kids_seen.update(webkit_children(pid))
        procs = [pid] + list(kids_seen)
        c0 = {q: cpu_seconds(q) for q in procs}
        t0 = time.time()
        time.sleep(idle_s)
        c1 = {q: cpu_seconds(q) for q in procs}
        rec["idle_wall_s"] = round(time.time() - t0, 2)
        rec["cpu_idle_s"] = {("app" if q == pid else kids_seen.get(q, str(q))): round((c1[q] or 0) - (c0[q] or 0), 3)
                             for q in procs}
        rec["cpu_idle_total_s"] = round(sum(rec["cpu_idle_s"].values()), 3)
        if autoflip:
            # めくりの開始は TERAVIEWER_AUTOFLIP_DELAY_MS（最初の描画から 17 秒後）。無操作の計測（3＋10 秒）の後になる
            if not wait_for("autoflip_done", autoflip * 1.5 + 60):
                rec["error"] = "autoflip timeout"
            else:
                rec["mem_after_flip"] = mem_snapshot(pid)
        rec["load_after"] = load_avg()
    finally:
        kids_seen.update(webkit_children(pid))
        os.kill(pid, signal.SIGTERM)
        t = time.time()
        while alive(pid) and time.time() - t < 10:
            time.sleep(0.1)
        if alive(pid):
            os.kill(pid, signal.SIGKILL)
        time.sleep(2)
        rec["webkit_left_after_exit"] = [k for k in kids_seen if alive(k)]
        rec["app_alive_after_exit"] = alive(pid)
    ls = lines()
    rec["log"] = [l for l in ls if l.startswith("TV_MEASURE")]
    for l in ls:
        for key in ("rust_main_ms", "setup_ms", "window_built_ms", "page_load_started_ms", "dom_ready_ms",
                    "content_ready_ms", "first_paint_ms"):
            m = re.search(key + r"=([\d.]+)", l)
            if m and key not in rec:
                rec[key] = float(m.group(1))
        if "autoflip_done" in l:
            rec["autoflip"] = l.split("autoflip_done", 1)[1].strip()
    return rec


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--screens", default="empty,epub,jpeg,heic,pdf")
    ap.add_argument("--autoflip", type=int, default=60)
    ap.add_argument("--idle", type=float, default=10.0)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    results = json.loads(out.read_text()) if out.exists() else []
    for run in range(a.runs):
        for screen in a.screens.split(","):
            flips = 0 if screen == "empty" else a.autoflip
            r = run_once(a.bin, screen, flips, a.idle, out.parent, f"{screen}-{run}-{int(time.time())}")
            r["run"] = run
            results.append(r)
            out.write_text(json.dumps(results, ensure_ascii=False, indent=1))
            print(json.dumps({k: r.get(k) for k in ("screen", "run", "load_before", "first_paint_ms", "cpu_idle_total_s", "error")}, ensure_ascii=False),
                  "mem", r.get("mem_idle", {}).get("total_cur"), r.get("mem_after_flip", {}).get("total_cur"), flush=True)
            time.sleep(2)


if __name__ == "__main__":
    main()
