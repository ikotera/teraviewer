// ui/ の画面を、画面に出さない WKWebView で描いて PNG にする（PLAN §8.11）。
//
// 画面がロックされている・ディスプレイが眠っているときは、本物のアプリの窓を `screencapture -l` で撮れない
// （WebKit が描画を止め、窓の画像も作れない）。そのときの代わりに、同じ ui/ の HTML・CSS・JS を、Tauri の代わりの
// 小さな仕掛け（invoke・listen・convertFileSrc）と、データの場所から作った一覧（scripts/ui_snapshot.py が作る JSON）で
// 描く。窓の枠・信号機のボタン・メニューバーは写らない（WebView の中だけ）。
//
// 使い方: swiftc -O scripts/ui_snapshot.swift -o <出力>
//         <出力> --ui ui --page index.html --boot boot.json --mock mock.json --covers <データの場所>/covers \
//                --appearance light|dark --size 1100x700 --out a.png [--wait 1.5]
// 標準出力に画面の report の行（first_paint・contrast 等）を出す。
import AppKit
import WebKit

var args = [String: String]()
var it = CommandLine.arguments.dropFirst().makeIterator()
while let k = it.next() { if k.hasPrefix("--"), let v = it.next() { args[String(k.dropFirst(2))] = v } }
func arg(_ k: String, _ d: String? = nil) -> String {
    guard let v = args[k] ?? d else { FileHandle.standardError.write("--\(k) が要る\n".data(using: .utf8)!); exit(2) }
    return v
}
let uiDir = URL(fileURLWithPath: arg("ui"), isDirectory: true).standardizedFileURL
let page = uiDir.appendingPathComponent(arg("page", "index.html"))
let boot = try! String(contentsOfFile: arg("boot"), encoding: .utf8)
let mock = try! String(contentsOfFile: arg("mock"), encoding: .utf8)
let coversDir = URL(fileURLWithPath: arg("covers", "/nonexistent"), isDirectory: true)
let dark = arg("appearance", "light") == "dark"
let size = arg("size", "1100x700").split(separator: "x").compactMap { Double($0) }
let out = arg("out")
let wait = Double(arg("wait", "1.5")) ?? 1.5

/// tvcover://localhost/<書籍 ID> → <covers>/<書籍 ID>.jpg（無ければ 404）
final class Covers: NSObject, WKURLSchemeHandler {
    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        let id = task.request.url?.lastPathComponent ?? ""
        let ok = id.range(of: "^[qf]1-[0-9a-f]{32}$", options: .regularExpression) != nil
        let file = coversDir.appendingPathComponent(id + ".jpg")
        if ok, let data = try? Data(contentsOf: file) {
            task.didReceive(HTTPURLResponse(url: task.request.url!, statusCode: 200, httpVersion: nil,
                                            headerFields: ["Content-Type": "image/jpeg"])!)
            task.didReceive(data)
        } else {
            task.didReceive(HTTPURLResponse(url: task.request.url!, statusCode: 404, httpVersion: nil, headerFields: [:])!)
        }
        task.didFinish()
    }
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

final class Bridge: NSObject, WKScriptMessageHandler {
    var onPaint: (() -> Void)?
    func userContentController(_ c: WKUserContentController, didReceive m: WKScriptMessage) {
        let line = "\(m.body)"
        print("REPORT", line)
        fflush(stdout)
        if line.hasPrefix("first_paint") || line.hasPrefix("reader_first_paint") || line.hasPrefix("settings_ready") {
            onPaint?()
            onPaint = nil
        }
    }
}

// Tauri の代わり（invoke は mock の JSON から答える。一覧の並べ替え・絞り込みは近似）
let shim = """
window.__TV__ = \(boot);
(function () {
  const M = \(mock);
  const post = (s) => window.webkit.messageHandlers.tv.postMessage(String(s));
  const cmp = new Intl.Collator('ja', { numeric: true, sensitivity: 'base' }).compare;
  function list(q) {
    let b = M.books.slice();
    if (q.section === 'recent') b = b.filter((x) => x.opened).sort((x, y) => y.opened - x.opened);
    else {
      const m = /^folder:(\\d+)$/.exec(q.section || '');
      if (m) b = b.filter((x) => x.folder === Number(m[1]));
      const key = { title: (x) => x.title, author: (x) => x.authors || '\\uffff', kind: (x) => x.kind };
      if (q.sort === 'size') b.sort((x, y) => x.size - y.size || cmp(x.title, y.title));
      else if (q.sort === 'added') b.sort((x, y) => y.added - x.added || cmp(x.title, y.title));
      else if (q.sort === 'opened') b.sort((x, y) => (y.opened || 0) - (x.opened || 0) || cmp(x.title, y.title));
      else { const k = key[q.sort] || key.title; b.sort((x, y) => cmp(k(x), k(y)) || cmp(x.title, y.title)); }
      if (q.reverse) b.reverse();
    }
    if (q.text) { const t = q.text.toLowerCase(); b = b.filter((x) => x.title.toLowerCase().includes(t) || (x.authors || '').toLowerCase().includes(t)); }
    return { books: b, total: M.books.length, sort: q.section === 'recent' ? 'opened' : q.sort, reverse: q.section === 'recent' ? false : q.reverse };
  }
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, a) => {
        if (cmd === 'report') { post(a.line); return null; }
        if (cmd === 'list_books') return list(a.query);
        if (cmd === 'folders') return M.folders;
        return null;
      },
      convertFileSrc: (p, s) => s + '://localhost/' + encodeURIComponent(p),
    },
    event: { listen: async () => () => {} },
  };
})();
"""

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let cfg = WKWebViewConfiguration()
cfg.setURLSchemeHandler(Covers(), forURLScheme: "tvcover")
let bridge = Bridge()
cfg.userContentController.add(bridge, name: "tv")
cfg.userContentController.addUserScript(WKUserScript(source: shim, injectionTime: .atDocumentStart, forMainFrameOnly: true))
let frame = NSRect(x: 0, y: 0, width: size[0], height: size[1])
let web = WKWebView(frame: frame, configuration: cfg)
web.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
// 画面の外に置いた窓（前面に出さない）
let win = NSWindow(contentRect: NSRect(x: -20000, y: -20000, width: size[0], height: size[1]),
                   styleMask: [.borderless], backing: .buffered, defer: false)
win.appearance = web.appearance
win.contentView = web
win.orderBack(nil)

bridge.onPaint = {
    DispatchQueue.main.asyncAfter(deadline: .now() + wait) {
        let sc = WKSnapshotConfiguration()
        sc.rect = frame
        web.takeSnapshot(with: sc) { img, err in
            guard let img, let tiff = img.tiffRepresentation, let rep = NSBitmapImageRep(data: tiff),
                  let png = rep.representation(using: .png, properties: [:]) else {
                print("SNAPSHOT_FAILED", err.map { "\($0)" } ?? "")
                exit(1)
            }
            try! png.write(to: URL(fileURLWithPath: out))
            print("SNAPSHOT", out, "\(rep.pixelsWide)x\(rep.pixelsHigh)")
            exit(0)
        }
    }
}
DispatchQueue.main.asyncAfter(deadline: .now() + 30) { print("TIMEOUT"); exit(1) }
web.loadFileURL(page, allowingReadAccessTo: uiDir)
app.run()
