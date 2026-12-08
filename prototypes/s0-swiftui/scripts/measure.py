#!/usr/bin/env python3
"""S0 SwiftUI 試作の計測（リリースビルド、各モード N 回、中央値）。

1 回の流れ:
  TERAVIEWER_MEASURE=<今の時刻> で `open -n -g`（LaunchServices。前面には出さない）から起動
  → 標準エラーの first_paint を待つ → 3 秒おく → footprint（本体＋本体が「責任者」の XPC プロセス。
    WebKit の WebContent・GPU・Networking 等。responsibility_get_pid_responsible_for_pid で特定し、
    同時に動く他のアプリの WebKit のプロセスを混ぜない）
  → ps の CPU 時間を 10 秒の間隔で 2 回読む（無操作時の CPU）
  → アプリ内のタイマーが自動でページをめくり終える（flips_done）のを待つ → 再び footprint と vmmap のピーク
  → 終了（SIGTERM）し、子プロセスが消えたかを確かめる
合成のキー・マウスのイベントは送らない。

使い方: scripts/measure.py [--runs 5] [--modes empty,epub,image,pdf,image_full] [--out results/raw/run.jsonl]
"""
import argparse
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time
import ctypes

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
APP = os.path.join(ROOT, "build/S0SwiftUI.app")
EXE_SUFFIX = "S0SwiftUI.app/Contents/MacOS/S0SwiftUI"
_lib = ctypes.CDLL(None)
_resp = _lib.responsibility_get_pid_responsible_for_pid
_resp.restype = ctypes.c_int
_resp.argtypes = [ctypes.c_int]
FLIP_AFTER = 16.0  # 最初の描画から自動めくりを始めるまで（3 秒＋無操作 10 秒の計測の後）


def procs():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
    d = {}
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3:
            d[int(parts[0])] = (int(parts[1]), parts[2])
    return d


def cpu_seconds(pid):
    r = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not r:
        return None
    # 形式: [時:]分:秒.百分の一
    parts = r.split(":")
    sec = 0.0
    for p in parts:
        sec = sec * 60 + float(p)
    return sec


def footprints(pids):
    """footprint -f bytes -j で各プロセスの phys_footprint（バイト）を返す"""
    if not pids:
        return {}
    with tempfile.NamedTemporaryFile(suffix=".json", delete=False) as f:
        path = f.name
    args = ["footprint", "-f", "bytes", "-j", path]
    for p in pids:
        args += ["-p", str(p)]
    subprocess.run(args, capture_output=True, text=True)
    try:
        d = json.load(open(path))
    except Exception:
        return {}
    finally:
        os.unlink(path)
    return {p["pid"]: {"name": p["name"], "footprint": p["footprint"]} for p in d.get("processes", [])}


def vmmap_peak(pid):
    out = subprocess.run(["vmmap", "--summary", str(pid)], capture_output=True, text=True).stdout
    cur = re.search(r"Physical footprint:\s+([\d.]+)([KMG])", out)
    peak = re.search(r"Physical footprint \(peak\):\s+([\d.]+)([KMG])", out)

    def mb(m):
        if not m:
            return None
        v = float(m.group(1))
        return v / 1024 if m.group(2) == "K" else v * 1024 if m.group(2) == "G" else v

    return mb(cur), mb(peak)


def load():
    return subprocess.run(["uptime"], capture_output=True, text=True).stdout.strip()


def wait_for(logpath, pattern, timeout):
    t_end = time.time() + timeout
    while time.time() < t_end:
        s = open(logpath).read()
        if pattern in s:
            return s
        time.sleep(0.1)
    return open(logpath).read()


def one_run(mode, logdir, idx):
    real_mode = "image" if mode.startswith("image") else mode
    env = dict(os.environ)
    env.update(TV_FLIP_AFTER=str(FLIP_AFTER if mode != "empty" else 0), TV_FLIPS="30", TV_FLIP_INTERVAL_MS="300")
    if mode == "image_full":
        env["TV_IMAGE_DECODE"] = "full"
    logpath = os.path.join(logdir, f"{mode}_{idx}.log")
    open(logpath, "w").close()
    rec = {"mode": mode, "run": idx, "uptime_start": load()}
    before = procs()
    envargs = []
    for k in ("TV_FLIP_AFTER", "TV_FLIPS", "TV_FLIP_INTERVAL_MS", "TV_IMAGE_DECODE"):
        if k in env:
            envargs += ["--env", f"{k}={env[k]}"]
    t0 = time.time()
    subprocess.run(["open", "-n", "-g", "--env", f"TERAVIEWER_MEASURE={t0!r}", *envargs, "--stderr", logpath,
                    APP, "--args", "--mode", real_mode], check=True)
    rec["open_s"] = round(time.time() - t0, 3)
    pid = None
    for _ in range(100):
        pid = next((q for q, v in procs().items() if q not in before and v[1].endswith(EXE_SUFFIX)), None)
        if pid:
            break
        time.sleep(0.05)
    if pid is None:
        raise RuntimeError("app did not start")

    class P:  # subprocess.Popen の代わり
        def __init__(self, pid):
            self.pid = pid

        def terminate(self):
            try:
                os.kill(self.pid, 15)
            except ProcessLookupError:
                pass

        def wait(self, timeout=5):
            t = time.time() + timeout
            while time.time() < t:
                if self.pid not in procs():
                    return
                time.sleep(0.2)
            raise subprocess.TimeoutExpired("app", timeout)

        def kill(self):
            try:
                os.kill(self.pid, 9)
            except ProcessLookupError:
                pass

    p = P(pid)
    try:
        s = wait_for(logpath, "first_paint", 90)
        m = re.search(r"first_paint draw_ms=([\d.]+) frame_ms=([\d.]+)", s)
        rec["first_draw_ms"] = float(m.group(1)) if m else None
        rec["first_frame_ms"] = float(m.group(2)) if m else None
        time.sleep(3)
        after = procs()
        # 本体が「責任者」になっているプロセス（WebKit の XPC 等）
        helpers = {q: v[1] for q, v in after.items() if q != p.pid and _resp(q) == p.pid}
        rec["helpers"] = {str(k): os.path.basename(v) for k, v in helpers.items()}
        fp = footprints([p.pid] + list(helpers))
        rec["fp_idle"] = {str(k): v for k, v in fp.items()}
        # 無操作時の CPU（10 秒）
        pids = [p.pid] + list(helpers)
        c0 = {q: cpu_seconds(q) for q in pids}
        time.sleep(10)
        c1 = {q: cpu_seconds(q) for q in pids}
        rec["idle_cpu_s"] = {}
        for q in pids:
            a, b = c0[q], c1[q]
            rec["idle_cpu_s"][str(q)] = round(b - a, 3) if a is not None and b is not None else None
        rec["uptime_idle"] = load()
        if mode != "empty":
            s = wait_for(logpath, "flips_done", 120)
            m = re.search(r"flip_summary (.*)", s)
            if m:
                rec["flip"] = {k: float(v) for k, v in (kv.split("=") for kv in m.group(1).split())}
            fp2 = footprints(pids)
            rec["fp_after_flip"] = {str(k): v for k, v in fp2.items()}
        cur, peak = vmmap_peak(p.pid)
        rec["vmmap_main_mb"] = cur
        rec["vmmap_main_peak_mb"] = peak
        rec["log_tail"] = [l.strip() for l in open(logpath) if l.startswith("TVM") and "flip i=" not in l]
    finally:
        p.terminate()
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
    time.sleep(2)
    alive = procs()
    rec["helpers_left"] = [h for h in rec.get("helpers", {}) if int(h) in alive]
    return rec


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--modes", default="empty,epub,image,pdf,image_full")
    ap.add_argument("--out", default=os.path.join(ROOT, "results/raw/measure.jsonl"))
    a = ap.parse_args()
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    logdir = os.path.join(os.path.dirname(a.out), "logs")
    os.makedirs(logdir, exist_ok=True)
    modes = a.modes.split(",")
    with open(a.out, "a") as out:
        for r in range(1, a.runs + 1):
            for mode in modes:  # モードを交互に回し、負荷の揺れを各モードに散らす
                rec = one_run(mode, logdir, r)
                out.write(json.dumps(rec, ensure_ascii=False) + "\n")
                out.flush()
                print(mode, r, rec.get("first_frame_ms"), rec.get("idle_cpu_s"), rec.get("uptime_idle"), flush=True)


if __name__ == "__main__":
    sys.exit(main())
