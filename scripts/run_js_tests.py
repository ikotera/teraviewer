#!/usr/bin/env python3
"""ui/ の JS の純粋な関数の試験を、画面に出さない WKWebView で動かす（S7。docs/steps/S7.md）。

使い方（リポジトリの直下で）: python3 -I scripts/run_js_tests.py
scripts/js_tests/*.html を順に開き、各ページが送る `FAIL …` と `done pass=N fail=M` を受け取る。失敗があれば終了コード 1。
WebKit の本物の DOM（DOMParser・Range・caretRangeFromPoint）で試すので、Node では試せない CFI と DOM の変換も試せる。
画面がロック中でも動く（窓を画面の外に置き、合成の操作は送らない）。
"""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SWIFT = r'''
import AppKit
import WebKit
let url = URL(fileURLWithPath: CommandLine.arguments[1])
let root = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
final class Bridge: NSObject, WKScriptMessageHandler {
    func userContentController(_ c: WKUserContentController, didReceive m: WKScriptMessage) {
        let line = "\(m.body)"
        print(line); fflush(stdout)
        if line.hasPrefix("done ") { exit(line.contains("fail=0") ? 0 : 1) }
    }
}
let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let cfg = WKWebViewConfiguration()
// 試験のページが ui/ の HTML・辞書を XMLHttpRequest で読めるようにする（library_menu.html。S10a）
cfg.preferences.setValue(true, forKey: "allowFileAccessFromFileURLs")
let b = Bridge()
cfg.userContentController.add(b, name: "tv")
let frame = NSRect(x: 0, y: 0, width: 900, height: 700)
let web = WKWebView(frame: frame, configuration: cfg)
let win = NSWindow(contentRect: NSRect(x: -20000, y: -20000, width: 900, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
win.contentView = web
win.orderBack(nil)
DispatchQueue.main.asyncAfter(deadline: .now() + 60) { print("TIMEOUT"); exit(2) }
web.loadFileURL(url, allowingReadAccessTo: root)
app.run()
'''


def main():
    tmp = Path(tempfile.gettempdir()) / "teraviewer-js-tests"
    tmp.mkdir(parents=True, exist_ok=True)
    src = tmp / "runner.swift"
    exe = tmp / "runner"
    if not exe.exists() or (src.read_text() if src.exists() else "") != SWIFT:
        src.write_text(SWIFT)
        subprocess.run(["swiftc", "-O", str(src), "-o", str(exe)], check=True)
    failed = 0
    for page in sorted((ROOT / "scripts" / "js_tests").glob("*.html")):
        r = subprocess.run([str(exe), str(page), str(ROOT)], capture_output=True, text=True, timeout=90)
        out = r.stdout.strip().splitlines()
        last = out[-1] if out else "(出力なし)"
        print(f"{page.name}: {last}")
        for l in out[:-1]:
            print("  " + l)
        if r.returncode != 0:
            failed += 1
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
