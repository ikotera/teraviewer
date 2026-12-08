// PDF の 1 ページの表示（PDFKit の PDFView、単ページ）。ファイルは Rust が読み、PDFDocument(data:) に渡す。
import AppKit
import PDFKit
import SwiftUI

struct PdfPagesView: NSViewRepresentable {
    func makeCoordinator() -> PdfController { PdfController() }
    func makeNSView(context: Context) -> PDFView { context.coordinator.makeView() }
    func updateNSView(_ nsView: PDFView, context: Context) {}
}

/// 描画の完了を知るための PDFPage の派生（PDFDocumentDelegate.classForPage で差し替える）
final class MeasuredPDFPage: PDFPage {
    static var onDraw: ((PDFPage) -> Void)?
    override func draw(with box: PDFDisplayBox, to context: CGContext) {
        super.draw(with: box, to: context)
        let me = self
        DispatchQueue.main.async { MeasuredPDFPage.onDraw?(me) }
    }
}

final class PdfController: NSObject, PDFDocumentDelegate, PageFlipTarget {
    private var view: PDFView!
    private var firstDone = false
    private var pending: (index: Int, t0: Double, t1: Double, done: (Double, Double, Bool, String) -> Void)?
    private var fallback: DispatchWorkItem?

    func classForPage() -> AnyClass { MeasuredPDFPage.self }

    func makeView() -> PDFView {
        let v = PDFView(frame: NSRect(x: 0, y: 0, width: 1200, height: 800))
        v.displayMode = .singlePage
        v.displaysPageBreaks = false
        v.autoScales = true
        v.backgroundColor = .underPageBackgroundColor
        view = v
        Flipper.shared.target = self
        MeasuredPDFPage.onDraw = { [weak self] page in self?.pageDrawn(page) }
        let url = Config.shared.assets.appendingPathComponent("generated/sample.pdf")
        let t0 = Measure.now()
        guard let data = RustCore.readFile(url), let doc = PDFDocument(data: data) else {
            Measure.log("pdf_error cannot open \(url.path)")
            return v
        }
        doc.delegate = self
        Measure.log(String(format: "pdf_open ms=%.1f pages=%d page0_class=%@", (Measure.now() - t0) * 1000, doc.pageCount,
                           String(describing: type(of: doc.page(at: 0)!))))
        v.document = doc
        if Config.shared.startPage > 0, let p = doc.page(at: Config.shared.startPage % doc.pageCount) { v.go(to: p) }
        return v
    }

    private func pageDrawn(_ page: PDFPage) {
        let idx = view.document?.index(for: page) ?? -1
        if !firstDone {
            firstDone = true
            let t = Measure.now()
            FrameWaiter.next(on: view) { f in Measure.reportFirst(drawAt: t, frameAt: f, extra: "page=\(idx)") }
            return
        }
        guard let p = pending, p.index == idx else { return }
        pending = nil
        fallback?.cancel()
        FrameWaiter.next(on: view) { f in p.done((p.t1 - p.t0) * 1000, (f - p.t0) * 1000, false, "page=\(idx) drawn=1") }
    }

    func flipNext(_ done: @escaping (Double, Double, Bool, String) -> Void) {
        guard let doc = view.document, doc.pageCount > 0, let curPage = view.currentPage else { return }
        let next = (doc.index(for: curPage) + 1) % doc.pageCount
        let t0 = Measure.now()
        view.go(to: doc.page(at: next)!)
        view.layoutSubtreeIfNeeded()
        let t1 = Measure.now()
        pending = (next, t0, t1, done)
        // 描画の呼び出しが無い（PDFKit が描画済みのタイルを再利用した）場合は、go(to:) の後の最初の刻みで表示とみなす
        var tick: Double?
        FrameWaiter.next(on: view) { f in tick = f }
        let fb = DispatchWorkItem { [weak self] in
            guard let self, let p = self.pending, p.index == next else { return }
            self.pending = nil
            p.done((p.t1 - p.t0) * 1000, ((tick ?? Measure.now()) - p.t0) * 1000, true, "page=\(next) drawn=0")
        }
        fallback = fb
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(250), execute: fb)
    }
}
