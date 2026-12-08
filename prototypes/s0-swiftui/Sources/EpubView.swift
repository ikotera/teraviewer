// EPUB の 1 章の表示（WKWebView）。本の資源はアプリ独自の URL スキーム tvbook:// で、Rust が読み出して返す（PLAN §5）。
import AppKit
import SwiftUI
import WebKit

struct EpubView: NSViewRepresentable {
    func makeCoordinator() -> EpubController { EpubController() }
    func makeNSView(context: Context) -> WKWebView { context.coordinator.makeWebView() }
    func updateNSView(_ nsView: WKWebView, context: Context) {}
}

/// tvbook://book/<本の中のパス> を assets/book/ の中だけから返す
final class BookSchemeHandler: NSObject, WKURLSchemeHandler {
    let root: URL
    init(root: URL) { self.root = root.standardizedFileURL }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard let url = task.request.url else { return }
        let rel = url.path.removingPercentEncoding ?? url.path
        let comps = rel.split(separator: "/").map(String.init)
        // ../ を含む名前は受け付けない。本の中のパスだけを返す
        guard !comps.isEmpty, !comps.contains(".."), !comps.contains(".") else { return fail(task, url, 403) }
        let file = comps.reduce(root) { $0.appendingPathComponent($1) }.standardizedFileURL
        guard file.path.hasPrefix(root.path + "/"), let data = RustCore.readFile(file) else { return fail(task, url, 404) }
        let type: String
        switch file.pathExtension.lowercased() {
        case "xhtml": type = "application/xhtml+xml"
        case "html", "htm": type = "text/html"
        case "css": type = "text/css"
        case "jpg", "jpeg": type = "image/jpeg"
        case "png": type = "image/png"
        case "svg": type = "image/svg+xml"
        case "otf", "ttf", "woff", "woff2": type = "font/\(file.pathExtension.lowercased())"
        default: type = "application/octet-stream"
        }
        let headers = [
            "Content-Type": type,
            "Content-Length": "\(data.count)",
            // 本の中のスクリプト・外部の資源を止める（http/https は読まない）
            "Content-Security-Policy": "default-src 'none'; style-src tvbook: 'unsafe-inline'; img-src tvbook: data:; font-src tvbook:",
        ]
        let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!
        task.didReceive(resp)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}

    private func fail(_ task: WKURLSchemeTask, _ url: URL, _ code: Int) {
        task.didFailWithError(NSError(domain: "tvbook", code: code))
    }
}

final class EpubController: NSObject, WKScriptMessageHandler, WKNavigationDelegate, PageFlipTarget {
    private var webView: WKWebView!
    private var pending: ((Double, Double, Bool, String) -> Void)?
    private var flipSentAt = 0.0
    private var navStart = 0.0

    func makeWebView() -> WKWebView {
        let cfg = WKWebViewConfiguration()
        let bookRoot = Config.shared.assets.appendingPathComponent("book")
        cfg.setURLSchemeHandler(BookSchemeHandler(root: bookRoot), forURLScheme: "tvbook")
        // 本の中のスクリプトは実行しない。アプリのスクリプトは別の世界（defaultClient）で動かす
        cfg.defaultWebpagePreferences.allowsContentJavaScript = false
        let ucc = cfg.userContentController
        ucc.add(self, contentWorld: .defaultClient, name: "tv")
        if let url = Bundle.main.url(forResource: "reader", withExtension: "js"),
           let src = try? String(contentsOf: url, encoding: .utf8) {
            ucc.addUserScript(WKUserScript(source: src, injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: .defaultClient))
        } else {
            Measure.log("error reader.js not found")
        }
        let wv = WKWebView(frame: NSRect(x: 0, y: 0, width: 1200, height: 800), configuration: cfg)
        wv.navigationDelegate = self
        wv.setValue(false, forKey: "drawsBackground")
        webView = wv
        Flipper.shared.target = self
        navStart = Measure.now()
        wv.load(URLRequest(url: URL(string: "tvbook://book/text/rashomon.xhtml")!))
        return wv
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Measure.log(String(format: "epub_did_finish ms_since_load=%.1f", (Measure.now() - navStart) * 1000))
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        Measure.log("epub_error \(error)")
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        Measure.log("epub_error_provisional \(error)")
    }

    func userContentController(_ ucc: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let m = message.body as? [String: Any], let type = m["type"] as? String else { return }
        let t = Measure.now()
        switch type {
        case "ready":
            let pages = m["pages"] as? Int ?? 0
            let info = (m["info"] as? [String: Any]).map { d in d.keys.sorted().map { "\($0)=\(d[$0]!)" }.joined(separator: ",") } ?? ""
            Measure.log("epub_ready pages=\(pages) info=\(info)")
            if Config.shared.startPage > 0 {
                webView.evaluateJavaScript("tvGo(\(Config.shared.startPage))", in: nil, in: .defaultClient) { _ in }
            }
            FrameWaiter.next(on: webView) { f in
                Measure.reportFirst(drawAt: t, frameAt: f, extra: "pages=\(pages)")
            }
        case "flip":
            // work: JS の仕事（performance.now は 1 ms 刻み）。frame: アプリが送ってから、WebContent の次のフレームの開始の
            // 知らせを受け取り、さらに次の表示の刻み（vsync）までの時間（画面に出るまでの近似）
            let work = m["work"] as? Double ?? .nan
            let jsFrame = m["frame"] as? Double ?? .nan
            let rt = (t - flipSentAt) * 1000
            let sent = flipSentAt
            let done = pending
            pending = nil
            FrameWaiter.next(on: webView) { f in
                done?(work, (f - sent) * 1000, true,
                      String(format: "page=%@ js_to_raf_ms=%.1f native_roundtrip_ms=%.2f", "\(m["page"] ?? "")", jsFrame, rt))
            }
        default:
            break
        }
    }

    func flipNext(_ done: @escaping (Double, Double, Bool, String) -> Void) {
        pending = done
        flipSentAt = Measure.now()
        webView.evaluateJavaScript("tvFlipMeasure(0)", in: nil, in: .defaultClient) { r in
            if case .failure(let e) = r { Measure.log("flip_js_error \(e)") }
        }
    }
}
