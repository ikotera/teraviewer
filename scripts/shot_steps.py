#!/usr/bin/env python3
"""teraviewer を確認用の初期状態で起動し、標準エラーの印（TV_MEASURE の行）が出るたびに自分の窓だけを撮る（S11）。

使い方（リポジトリの直下で）:
  python3 -I scripts/shot_steps.py --bin dist/teraviewer.app/Contents/MacOS/teraviewer --winid <winid の実行ファイル> \\
      --data <スクラッチのデータの場所> --shot 'sync_banner_shown=banner.png' --shot 'sync_go=after-go.png' \\
      [--until sync_go] [--window reader] [--delay 1.2] [--env TERAVIEWER_OPEN=0 ...]

- `--shot <印>=<画像>`: その印を含む行が出てから `--delay` 秒後に撮る（順に。同じ印は 1 回）。
- `--until <印>`: その行が出て最後の撮影が済んだら終える（無ければ全部撮ったら終える）。60 秒で打ち切る。
- データの場所は必ずスクラッチ（TERAVIEWER_DATA_DIR）。合成のキー・マウスは送らない。前面に割り込まない
  （TERAVIEWER_BACKGROUND=1）。最後に必ず終了させ、TV_MEASURE の行を出す。
"""
import argparse
import os
import signal
import subprocess
import threading
import time

ap = argparse.ArgumentParser()
ap.add_argument("--bin", required=True)
ap.add_argument("--winid", required=True)
ap.add_argument("--data", required=True)
ap.add_argument("--shot", action="append", default=[])
ap.add_argument("--until", default="")
ap.add_argument("--env", action="append", default=[])
ap.add_argument("--window", default="reader")
ap.add_argument("--delay", type=float, default=1.2)
ap.add_argument("--timeout", type=float, default=60)
a = ap.parse_args()

env = dict(os.environ, TERAVIEWER_DATA_DIR=a.data, TERAVIEWER_BACKGROUND="1", TERAVIEWER_MEASURE="1",
           TERAVIEWER_NO_SCAN=os.environ.get("TERAVIEWER_NO_SCAN", "1"))
for kv in a.env:
    k, v = kv.split("=", 1)
    env[k] = v
shots = [tuple(s.split("=", 1)) for s in a.shot]
p = subprocess.Popen([a.bin], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
lines = []
seen = {}
cv = threading.Condition()


def rd():
    for line in p.stderr:
        with cv:
            lines.append(line.rstrip())
            for m, _ in shots + [(a.until, "")]:
                if m and m in line and m not in seen:
                    seen[m] = time.time()
            cv.notify_all()


def shoot(out):
    rows = subprocess.run([a.winid, str(p.pid)], capture_output=True, text=True).stdout.splitlines()
    wins = []
    for l in rows:
        parts = l.split(" ", 6)
        if "layer=0" not in l or "onscreen=true" not in l:
            continue
        w, h = map(int, parts[1].split("x"))
        wins.append((int(parts[0]), w, h))
    wins.sort(key=lambda x: x[1] * x[2], reverse=True)
    if not wins:
        print("窓が無い")
        return
    if a.window == "library":
        pick = min(wins, key=lambda x: x[0])  # 最初に作った窓
    elif a.window == "settings":
        pick = min(wins, key=lambda x: x[1] * x[2])
    else:
        pick = max(wins, key=lambda x: x[0])  # 最後に作った窓（読書の窓）
    r = subprocess.run(["screencapture", "-x", "-o", "-l", str(pick[0]), out], capture_output=True, text=True)
    print("screencapture", out, pick, "rc", r.returncode, r.stderr.strip())


threading.Thread(target=rd, daemon=True).start()
t_end = time.time() + a.timeout
try:
    for marker, out in shots:
        with cv:
            cv.wait_for(lambda: marker in seen or time.time() > t_end, timeout=max(0, t_end - time.time()))
        if marker not in seen:
            print(marker, "が来ない")
            break
        time.sleep(a.delay)
        shoot(out)
    if a.until:
        with cv:
            cv.wait_for(lambda: a.until in seen, timeout=max(0, t_end - time.time()))
        time.sleep(a.delay)
finally:
    p.send_signal(signal.SIGTERM)
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
    time.sleep(0.3)
    for l in lines:
        if l.startswith("TV_MEASURE") or "error" in l.lower() or "panic" in l.lower():
            print(l)
