#!/usr/bin/env python3
"""読書の窓を確認用の状態で起動し、WebView の中身を PNG に撮る（docs/steps/S6.md）。

画面がロック中でも撮れる（アプリの中で WKWebView の takeSnapshot を呼ぶ。TERAVIEWER_SNAPSHOT）。窓の枠・信号機・
メニューバーは写らない。合成のキー・マウスの操作は送らない（状態は環境変数で作る）。

使い方（リポジトリの直下で）:
  python3 -I scripts/shot_reader.py --bin <teraviewer の実行ファイル> --data <スクラッチのデータの場所> \\
      --out a.png [--open 0] [--page 0] [--theme light|dark] [--size 1100x760] \\
      [--env LAYOUT=spread --env CROP=1 --env THUMBS=1 --env ZOOM=2 --env FULLSCREEN_UI=1 --env SNAPSHOT_STEPS=3]
--env の名前には TERAVIEWER_ を付けない。データの場所は必ずスクラッチ（TERAVIEWER_DATA_DIR）。
"""
import argparse
import os
import signal
import subprocess
import sys
import time

ap = argparse.ArgumentParser()
ap.add_argument("--bin", required=True)
ap.add_argument("--data", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--open", default="0")
ap.add_argument("--page", default="0")
ap.add_argument("--theme", default="light")
ap.add_argument("--size", default="1100x760")
ap.add_argument("--env", action="append", default=[])
ap.add_argument("--timeout", type=float, default=40)
a = ap.parse_args()

w, h = a.size.split("x")
env = dict(os.environ)
env.update({
    "TERAVIEWER_DATA_DIR": a.data,
    "TERAVIEWER_BACKGROUND": "1",
    "TERAVIEWER_NO_SCAN": "1",
    "TERAVIEWER_MEASURE": "1",
    "TERAVIEWER_OPEN": a.open,
    "TERAVIEWER_PAGE": a.page,
    "TERAVIEWER_THEME": a.theme,
    "TERAVIEWER_WIN_W": w,
    "TERAVIEWER_WIN_H": h,
    "TERAVIEWER_WIN_X": "60",
    "TERAVIEWER_WIN_Y": "60",
    "TERAVIEWER_SNAPSHOT": os.path.abspath(a.out),
})
for kv in a.env:
    k, v = kv.split("=", 1)
    env["TERAVIEWER_" + k] = v
log = os.path.abspath(a.out) + ".log"
with open(log, "w") as errf:
    p = subprocess.Popen([a.bin], env=env, stderr=errf, stdout=subprocess.DEVNULL)
lines = []
t0 = time.time()
ok = False
try:
    while time.time() - t0 < a.timeout:
        lines = open(log, errors="ignore").read().splitlines()
        done = [l for l in lines if "snapshot_done" in l]
        if done:
            ok = "ok=1" in done[0]
            break
        if p.poll() is not None:
            break
        time.sleep(0.1)
finally:
    p.send_signal(signal.SIGTERM)
    try:
        p.wait(10)
    except subprocess.TimeoutExpired:
        p.kill()
    lines = open(log, errors="ignore").read().splitlines()
    os.remove(log)
for l in lines:
    if l.startswith("TV_MEASURE") and any(k in l for k in ("reader_", "snapshot", "js_error", "contrast", "epub_", "pdf_")):
        print(l)
print("OK" if ok else "FAILED", a.out)
sys.exit(0 if ok else 1)
