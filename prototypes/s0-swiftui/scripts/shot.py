#!/usr/bin/env python3
"""試作の窓だけを screencapture -l <窓ID> で撮る（他の窓・画面全体は撮らない）。
使い方: scripts/shot.py <mode> <start_page> <出力 PNG>
"""
import os
import re
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
EXE = os.path.join(ROOT, "build/S0SwiftUI.app/Contents/MacOS/S0SwiftUI")


def main():
    mode, page, out = sys.argv[1], sys.argv[2], sys.argv[3]
    log = os.path.join(ROOT, "build/logs/shot.log")
    os.makedirs(os.path.dirname(log), exist_ok=True)
    env = dict(os.environ, TERAVIEWER_MEASURE=repr(time.time()), TV_START_PAGE=page)
    with open(log, "w") as f:
        p = subprocess.Popen([EXE, "--mode", mode], stderr=f, env=env)
    try:
        wid = None
        for _ in range(120):
            s = open(log).read()
            m = re.search(r"window_id=(\d+)", s)
            if m:
                wid = m.group(1)
            if "first_paint" in s:
                break
            time.sleep(0.25)
        time.sleep(2.0)
        r = subprocess.run(["screencapture", "-x", "-o", "-l", wid, out], capture_output=True, text=True)
        print("screencapture", r.returncode, r.stderr.strip(), "window", wid)
        print("".join(l for l in open(log) if l.startswith("TVM")))
    finally:
        p.terminate()
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            p.kill()


if __name__ == "__main__":
    main()
