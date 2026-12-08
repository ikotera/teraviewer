#!/usr/bin/env python3
"""teraviewer.app の計測（PLAN §11。S0 と同じ方法）。

使い方（リポジトリの直下で）:
  python3 -I scripts/measure_app.py --app dist/teraviewer.app --data <スクラッチのデータの場所> --runs 5 \\
      --out <結果.json> [--autoscroll 600] [--label 1000冊]

1 回の手順（合成のキー・マウスイベントは送らない）:
  1. `uptime` の負荷を記録し、起動直前の時刻を TERAVIEWER_MEASURE で渡して `open -n -g -F` で起動する
     （LaunchServices 経由。前面に出さない。直接 exec すると WebKit の子プロセスがアプリの子として数えられない）
  2. 画面の最初の描画の行（first_paint）を待つ
  3. 3 秒待ってメモリ（phys_footprint を proc_pid_rusage で読む。本体＋WebKit の子プロセス）
  4. 10 秒間の CPU 時間の増分（ps -o time=。本体＋WebKit の子プロセス）
  5. --autoscroll があれば、アプリ内のタイマーの自動スクロール（TERAVIEWER_AUTOSCROLL）の間の CPU とフレームの間隔、
     終わった後のメモリ
  6. 終了させ（SIGTERM）、WebKit の子プロセスも消えたことを確かめる
データの場所は必ずスクラッチ（TERAVIEWER_DATA_DIR）。画面がロック中・ディスプレイが眠っていると WebKit が描画を止める
（first_paint の行の visibility=hidden）ので、その回の値は参考にとどめる。
"""
import argparse
import ctypes
import json
import os
import re
import signal
import statistics
import struct
import subprocess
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


def footprint(pid: int):
    """phys_footprint（MB）。`footprint` コマンドと同じ値（task の phys_footprint）を proc_pid_rusage で読む。
    `footprint` コマンドは画面がロック中だと応答しないことがあった（PLAN §12）"""
    buf = ctypes.create_string_buffer(512)
    if _lib.proc_pid_rusage(ctypes.c_int(pid), ctypes.c_int(4), buf) != 0:  # RUSAGE_INFO_V4
        return None
    # rusage_info_v4: uuid[16]、続けて uint64 の user_time, system_time, pkg_idle_wkups, interrupt_wkups,
    # pageins, wired_size, resident_size, phys_footprint, …
    phys = struct.unpack_from("<16x8Q", buf.raw)[7]
    return round(phys / 1024 / 1024, 1)


def cpu_seconds(pid: int):
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not out:
        return None
    secs = 0.0
    for p in out.replace("-", ":").split(":"):
        secs = secs * 60 + float(p)
    return secs


def mem_snapshot(app_pid: int) -> dict:
    procs = {app_pid: "app"}
    procs.update(webkit_children(app_pid))
    snap = {f"{name}:{pid}": footprint(pid) for pid, name in procs.items()}
    snap["total"] = round(sum(v or 0 for v in snap.values()), 1)
    return snap


def cpu_total(pids) -> float:
    return sum(cpu_seconds(p) or 0 for p in pids)


def load_avg() -> str:
    return subprocess.run(["uptime"], capture_output=True, text=True).stdout.strip().split("load averages:")[-1].strip()


def alive(pid: int) -> bool:
    return subprocess.run(["ps", "-p", str(pid)], capture_output=True).returncode == 0


def run_once(app: Path, data: str, autoscroll: int, idle_s: float, logdir: Path, tag: str) -> dict:
    binary = str(app / "Contents/MacOS/teraviewer")
    errf = logdir / f"{tag}.stderr.log"
    errf.write_text("")
    before = set(int(x) for x in subprocess.run(["pgrep", "-f", binary], capture_output=True, text=True).stdout.split())
    envs = {
        "TERAVIEWER_DATA_DIR": data,
        "TERAVIEWER_BACKGROUND": "1",
        "TERAVIEWER_WIN_W": "1100",
        "TERAVIEWER_WIN_H": "720",
        "TERAVIEWER_VIEW": "grid",
        "TERAVIEWER_THEME": "light",
        # 自動スクロールは、無操作の CPU の計測（最初の描画＋3 秒＋10 秒）が終わってから始める
        "TERAVIEWER_AUTOSCROLL": str(autoscroll),
        "TERAVIEWER_AUTOSCROLL_DELAY_MS": "15000",
        "TERAVIEWER_AUTOSCROLL_PX": "12",
    }
    rec: dict = {"load_before": load_avg()}
    envs["TERAVIEWER_MEASURE"] = f"{time.time() * 1000:.1f}"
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

    kids = {}
    try:
        if not wait_for("first_paint", 60):
            rec["error"] = "first paint timeout"
            return rec
        time.sleep(3)
        rec["mem_idle"] = mem_snapshot(pid)
        kids.update(webkit_children(pid))
        procs = [pid] + list(kids)
        c0 = cpu_total(procs)
        time.sleep(idle_s)
        rec["cpu_idle_s"] = round(cpu_total(procs) - c0, 3)
        if autoscroll:
            if wait_for("autoscroll_start", 30):
                c0 = cpu_total(procs)
                t0 = time.time()
                if wait_for("autoscroll_done", autoscroll / 30 + 60):
                    rec["cpu_scroll_s"] = round(cpu_total(procs) - c0, 3)
                    rec["scroll_wall_s"] = round(time.time() - t0, 2)
                    rec["mem_after_scroll"] = mem_snapshot(pid)
                else:
                    rec["error"] = "autoscroll timeout"
            else:
                rec["error"] = "autoscroll did not start"
        rec["load_after"] = load_avg()
    finally:
        kids.update(webkit_children(pid))
        os.kill(pid, signal.SIGTERM)
        t = time.time()
        while alive(pid) and time.time() - t < 10:
            time.sleep(0.1)
        if alive(pid):
            os.kill(pid, signal.SIGKILL)
        time.sleep(2)
        rec["webkit_left_after_exit"] = [k for k in kids if alive(k)]
        rec["app_alive_after_exit"] = alive(pid)
    ls = lines()
    rec["log"] = [l for l in ls if l.startswith("TV_MEASURE")]
    for l in ls:
        m = re.search(r"TV_MEASURE (\w+).*t_ms=([\d.]+)", l)
        if m and m.group(1) + "_ms" not in rec:
            rec[m.group(1) + "_ms"] = float(m.group(2))
        if "first_paint" in l:
            v = re.search(r"visibility=(\w+)", l)
            rec["visibility"] = v.group(1) if v else None
            vs = re.search(r"version_shown=(\S+)", l)
            rec["version_shown"] = vs.group(1) if vs else None
        if "autoscroll_done" in l:
            rec["autoscroll"] = l.split("autoscroll_done", 1)[1].strip()
    return rec


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--app", required=True)
    ap.add_argument("--data", required=True)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--autoscroll", type=int, default=0)
    ap.add_argument("--idle", type=float, default=10.0)
    ap.add_argument("--label", default="")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    results = []
    for run in range(a.runs):
        r = run_once(Path(a.app).resolve(), a.data, a.autoscroll, a.idle, out.parent, f"{a.label}-{run}-{int(time.time())}")
        r["run"] = run
        r["label"] = a.label
        results.append(r)
        print(json.dumps({k: v for k, v in r.items() if k != "log"}, ensure_ascii=False), flush=True)
        time.sleep(2)
    out.write_text(json.dumps(results, ensure_ascii=False, indent=1))
    ok = [r for r in results if "error" not in r]
    def med(k):
        v = [r[k] for r in ok if r.get(k) is not None]
        return statistics.median(v) if v else None
    summary = {
        "label": a.label,
        "runs_ok": len(ok),
        "first_paint_ms_median": med("first_paint_ms"),
        "first_paint_ms_all": [r.get("first_paint_ms") for r in ok],
        "mem_idle_total_mb_median": statistics.median([r["mem_idle"]["total"] for r in ok]) if ok else None,
        "cpu_idle_s_median": med("cpu_idle_s"),
        "cpu_scroll_s_median": med("cpu_scroll_s"),
        "mem_after_scroll_mb_median": statistics.median([r["mem_after_scroll"]["total"] for r in ok if "mem_after_scroll" in r])
        if any("mem_after_scroll" in r for r in ok) else None,
        "visibility": sorted({r.get("visibility") for r in ok}),
        "loads": [r["load_before"] for r in results],
    }
    print("SUMMARY", json.dumps(summary, ensure_ascii=False))


if __name__ == "__main__":
    main()
