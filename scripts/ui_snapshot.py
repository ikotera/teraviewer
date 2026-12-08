#!/usr/bin/env python3
"""ui/ の画面を、画面に出さない WKWebView（scripts/ui_snapshot.swift）で描いて PNG にする（PLAN §8.11）。

画面がロックされている・ディスプレイが眠っているときに、本物のアプリの窓の代わりに画面を確かめるためのもの。
データの場所（TERAVIEWER_DATA_DIR と同じ。スクラッチのものに限る）の library.sqlite3 を読み取り専用で開き、
アプリの list_books・folders と同じ形の JSON を作って渡す。窓の枠・信号機・メニューバーは写らない。

使い方（リポジトリの直下で）:
  swiftc -O scripts/ui_snapshot.swift -o <snap>
  python3 -I scripts/ui_snapshot.py --snap <snap> --data <データの場所> --out a.png \
      [--page index.html|reader.html|settings.html] [--appearance light|dark] [--size 1100x700] \
      [--state view=list --state sort=size ...] [--env select=1 --env contrast=1 ...] [--reader-index 0]
"""
import argparse
import json
import os
import sqlite3
import subprocess
import sys
import tempfile

ap = argparse.ArgumentParser()
ap.add_argument("--snap", required=True)
ap.add_argument("--data", required=True)
ap.add_argument("--out", required=True)
ap.add_argument("--page", default="index.html")
ap.add_argument("--appearance", default="light")
ap.add_argument("--size", default="1100x700")
ap.add_argument("--state", action="append", default=[])
ap.add_argument("--env", action="append", default=[])
ap.add_argument("--reader-index", type=int, default=0)
ap.add_argument("--version", default=None)
ap.add_argument("--wait", default="1.5")
a = ap.parse_args()

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
strings = {k: v for k, v in json.load(open(os.path.join(root, "ui/strings/ja.json"), encoding="utf-8")).items()
           if not k.startswith("_")}
if a.version is None:
    import re
    a.version = re.search(r'\[workspace.package\][^\[]*?version = "([^"]+)"', open(os.path.join(root, "Cargo.toml")).read()).group(1)

db = sqlite3.connect(f"file:{os.path.join(a.data, 'library.sqlite3')}?mode=ro", uri=True)
covers = os.path.join(a.data, "covers")
rows = db.execute("""SELECT b.id, b.book_id, b.folder_id, b.title, b.authors, b.kind, b.pages, b.size, b.added_at,
                     b.last_opened, b.missing, b.error, p.progress, f.path, b.rel_path
                     FROM books b JOIN folders f ON f.id = b.folder_id LEFT JOIN positions p ON p.book_id = b.book_id""").fetchall()
books = []
for r in rows:
    cover = 1 if os.path.exists(os.path.join(covers, r[1] + ".jpg")) else 2 if os.path.exists(os.path.join(covers, r[1] + ".none")) else 0
    books.append(dict(row=r[0], id=r[1], folder=r[2], title=r[3], authors=r[4], kind=r[5], pages=r[6], size=r[7], added=r[8],
                      opened=r[9], missing=bool(r[10]), error=r[11] is not None, progress=r[12], cover=cover,
                      path=os.path.join(r[13], r[14])))
folders = [dict(id=f[0], name=os.path.basename(f[1]), path=f[1], missing=not os.path.isdir(f[1]))
           for f in db.execute("SELECT id, path FROM folders ORDER BY id")]

state = dict(format=1, window=None, view="grid", theme=a.appearance, sort="title", reverse=False, section="all",
             sidebar_hidden=False, lang=None)
for kv in a.state:
    k, v = kv.split("=", 1)
    state[k] = {"true": True, "false": False}.get(v, v)
env = dict(view=None, theme=None, section=None, select=None, search=None, sort=None, reverse=None, measure=True,
           measure_start_ms=None, autoscroll=0, autoscroll_delay_ms=1000, autoscroll_px=12, contrast=False,
           background=True, win_w=None, win_h=None, win_x=None, win_y=None, open=None, settings=False, no_scan=True,
           lang=None)
for kv in a.env:
    k, v = kv.split("=", 1)
    env[k] = int(v) if v.isdigit() else {"true": True, "false": False}.get(v, v)
kind = {"index.html": "library", "reader.html": "reader", "settings.html": "settings"}[a.page]
extra = None
if kind == "reader":
    import time
    b = sorted(books, key=lambda x: x["title"])[a.reader_index]
    extra = dict(row=b["row"], id=b["id"], title=b["title"], authors=b["authors"], kind=b["kind"], pages=b["pages"],
                 path=b["path"], opened=int(time.time() * 1000))
boot = dict(kind=kind, version=a.version, lang="ja", strings=strings, state=state, env=env, data_dir=a.data, extra=extra)
with tempfile.TemporaryDirectory() as td:
    bp, mp = os.path.join(td, "boot.json"), os.path.join(td, "mock.json")
    json.dump(boot, open(bp, "w", encoding="utf-8"), ensure_ascii=False)
    json.dump(dict(books=books, folders=folders), open(mp, "w", encoding="utf-8"), ensure_ascii=False)
    r = subprocess.run([a.snap, "--ui", os.path.join(root, "ui"), "--page", a.page, "--boot", bp, "--mock", mp,
                        "--covers", covers, "--appearance", a.appearance, "--size", a.size, "--out", a.out, "--wait", a.wait],
                       capture_output=True, text=True, timeout=60)
    sys.stdout.write(r.stdout)
    sys.stderr.write(r.stderr)
    sys.exit(r.returncode)
