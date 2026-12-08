#!/usr/bin/env python3
"""比較の基準: 同じ PDF・画像をプレビュー（Preview.app）で開いたときの phys_footprint。

- プレビューが既に動いていたら（利用者の書類が開いている可能性があるので）何もしないで終える。
- `open -g`（前面に出さない）で、窓の復元を使わない引数（-ApplePersistenceIgnoreState YES）を付けて開く。
- 6 秒待って footprint（本体＋本体が責任者のプロセス）を測り、SIGTERM で閉じる。
使い方: scripts/measure_preview.py [--runs 5] [--out results/raw/preview.jsonl]
"""
import argparse
import ctypes
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from measure import footprints, load, procs  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GEN = os.path.join(ROOT, "assets/generated")
_lib = ctypes.CDLL(None)
_resp = _lib.responsibility_get_pid_responsible_for_pid
_resp.restype = ctypes.c_int
_resp.argtypes = [ctypes.c_int]
PREVIEW = "/System/Applications/Preview.app/Contents/MacOS/Preview"


def preview_pid():
    return next((q for q, v in procs().items() if v[1] == PREVIEW), None)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", default=os.path.join(ROOT, "results/raw/preview.jsonl"))
    a = ap.parse_args()
    if preview_pid():
        print("Preview is already running; skip (利用者の書類に触れない)")
        return 0
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    targets = {"pdf": "sample.pdf", "jpg": "page_01.jpg", "heic": "page_02.heic"}
    with open(a.out, "a") as out:
        for r in range(1, a.runs + 1):
            for kind, name in targets.items():
                path = os.path.join(GEN, name)
                rec = {"kind": kind, "run": r, "uptime": load()}
                subprocess.run(["open", "-g", "-a", "Preview", path, "--args", "-ApplePersistenceIgnoreState", "YES"], check=True)
                pid = None
                for _ in range(100):
                    pid = preview_pid()
                    if pid:
                        break
                    time.sleep(0.1)
                if pid is None:
                    raise RuntimeError("Preview did not start")
                time.sleep(6)
                helpers = [q for q in procs() if q != pid and _resp(q) == pid]
                fp = footprints([pid] + helpers)
                rec["fp"] = {str(k): v for k, v in fp.items()}
                os.kill(pid, 15)
                for _ in range(50):
                    if not preview_pid():
                        break
                    time.sleep(0.2)
                else:
                    os.kill(pid, 9)
                time.sleep(1.5)
                out.write(json.dumps(rec, ensure_ascii=False) + "\n")
                out.flush()
                tot = sum(v["footprint"] for v in fp.values()) / 2**20
                print(kind, r, f"{tot:.1f} MB", {v['name']: round(v['footprint'] / 2**20, 1) for v in fp.values()}, flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
