#!/usr/bin/env python3
"""試作を1つの画面で起動し、最初の描画の後に自分の窓だけを `screencapture -l` で撮って終了する。

使い方: python3 -I scripts/shot.py --bin <実行ファイル> --winid <winid の実行ファイル> --screen epub --page 0 --out a.png
合成のキー・マウスイベントは送らない（ページは TERAVIEWER_START_PAGE で指定）。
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
ap.add_argument("--screen", required=True)
ap.add_argument("--page", type=int, default=0)
ap.add_argument("--wait", type=float, default=1.5)
ap.add_argument("--out", required=True)
a = ap.parse_args()

env = dict(os.environ, TERAVIEWER_SCREEN=a.screen, TERAVIEWER_START_PAGE=str(a.page),
           TERAVIEWER_MEASURE=f"{time.time() * 1000:.1f}")
p = subprocess.Popen([a.bin], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
ev = threading.Event()
lines = []


def rd():
    for line in p.stderr:
        lines.append(line.rstrip())
        if "first_paint_ms=" in line or "log error" in line:
            ev.set()


threading.Thread(target=rd, daemon=True).start()
try:
    ev.wait(60)
    time.sleep(a.wait)
    out = subprocess.run([a.winid, str(p.pid)], capture_output=True, text=True).stdout.split("\n")
    wins = [l.split() for l in out if "layer=0" in l and "onscreen=true" in l]
    print("windows:", out)
    if wins:
        r = subprocess.run(["screencapture", "-x", "-o", "-l", wins[0][0], a.out], capture_output=True, text=True)
        print("screencapture rc", r.returncode, r.stderr.strip())
finally:
    p.send_signal(signal.SIGTERM)
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    for l in lines:
        print(l)
