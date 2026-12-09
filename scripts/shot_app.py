#!/usr/bin/env python3
"""teraviewer を確認用の初期状態で起動し、自分の窓だけを `screencapture -l` で撮って終了する（PLAN §8.11）。

使い方（リポジトリの直下で）:
  python3 -I scripts/shot_app.py --bin dist/teraviewer.app/Contents/MacOS/teraviewer --winid <winid の実行ファイル> \
      --data <スクラッチのデータの場所> --out a.png [--env TERAVIEWER_VIEW=list --env TERAVIEWER_THEME=dark ...] \
      [--window library|reader|settings] [--wait 2.5]

- データの場所は必ずスクラッチ（TERAVIEWER_DATA_DIR）。利用者のライブラリには触れない。
- 合成のキー・マウスイベントは送らない。表示モード・配色・選択は環境変数（TERAVIEWER_VIEW 等）で指定する。
- 前面に割り込まない（TERAVIEWER_BACKGROUND=1）。撮ったら必ず終了させる。
- 標準エラーの TV_MEASURE の行（first_paint・contrast 等）をそのまま出す。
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
ap.add_argument("--out", required=True)
ap.add_argument("--env", action="append", default=[])
ap.add_argument("--window", default="library", help="撮る窓: library（いちばん大きい窓）/ reader / settings（題名か大きさで選ぶ）")
ap.add_argument("--title", default="", help="撮る窓の題名（画面収録の許可があれば使う）")
ap.add_argument("--wait", type=float, default=2.5)
ap.add_argument("--wait-for", default="first_paint", help="標準エラーにこの文字列が出てから --wait 秒待って撮る（例 epub_switch）")
a = ap.parse_args()

env = dict(os.environ, TERAVIEWER_DATA_DIR=a.data, TERAVIEWER_BACKGROUND="1", TERAVIEWER_MEASURE="1",
           TERAVIEWER_NO_SCAN=os.environ.get("TERAVIEWER_NO_SCAN", "1"))
for kv in a.env:
    k, v = kv.split("=", 1)
    env[k] = v
p = subprocess.Popen([a.bin], env=env, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
ev = threading.Event()
lines = []


def rd():
    for line in p.stderr:
        lines.append(line.rstrip())
        if a.wait_for in line:
            ev.set()


threading.Thread(target=rd, daemon=True).start()
try:
    if not ev.wait(60):
        print(a.wait_for, "が来ない")
    time.sleep(a.wait)
    out = subprocess.run([a.winid, str(p.pid)], capture_output=True, text=True).stdout.splitlines()
    wins = []
    for l in out:
        parts = l.split(" ", 6)
        if "layer=0" not in l or "onscreen=true" not in l:
            continue
        w, h = map(int, parts[1].split("x"))
        name = l.split("name=", 1)[1] if "name=" in l else ""
        wins.append((int(parts[0]), w, h, name))
    print("windows:", wins)
    pick = None
    if a.title:
        pick = next((x for x in wins if a.title in x[3]), None)
    if pick is None and wins:
        wins.sort(key=lambda x: x[1] * x[2], reverse=True)
        if a.window == "library":
            pick = wins[0]
        elif a.window == "settings":
            pick = min(wins, key=lambda x: x[1] * x[2])
        else:  # reader: 2 番目に大きい窓（ライブラリの次）
            pick = wins[1] if len(wins) > 1 else wins[0]
    if pick:
        r = subprocess.run(["screencapture", "-x", "-o", "-l", str(pick[0]), a.out], capture_output=True, text=True)
        print("screencapture", pick, "rc", r.returncode, r.stderr.strip())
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
