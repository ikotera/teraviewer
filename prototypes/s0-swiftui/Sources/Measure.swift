// 計測の仕組み（PLAN §8.5）。TERAVIEWER_MEASURE に起動側の時刻（UNIX 時刻の秒、小数）が入っていれば、
// 最初の描画までの時間とページめくりの時間を標準エラーに "TVM ..." の行で出す。
import AppKit
import QuartzCore
import SwiftUI

enum Measure {
    static let start: Double? = ProcessInfo.processInfo.environment["TERAVIEWER_MEASURE"].flatMap(Double.init)
    static var enabled: Bool { start != nil }
    private static var firstReported = false

    static func now() -> Double { Date().timeIntervalSince1970 }
    static func mono() -> Double { CACurrentMediaTime() }

    static func log(_ s: String) {
        FileHandle.standardError.write("TVM \(s)\n".data(using: .utf8)!)
    }

    /// 最初の描画を報告する（1 回だけ）。drawMs は描画の呼び出しの時刻、frameMs はその後の最初の表示の刻み。
    static func reportFirst(drawAt: Double, frameAt: Double, extra: String = "") {
        guard !firstReported else { return }
        firstReported = true
        if let s = start {
            log(String(format: "first_paint draw_ms=%.1f frame_ms=%.1f %@", (drawAt - s) * 1000, (frameAt - s) * 1000, extra))
        }
        Flipper.shared.scheduleIfNeeded()
    }
}

/// 次の表示の刻み（vsync）で 1 回だけ呼ぶ。NSView.displayLink（macOS 14 以降）を使う。
final class FrameWaiter: NSObject {
    private var link: CADisplayLink?
    private var done: ((Double) -> Void)?
    private static var live = Set<FrameWaiter>()

    static func next(on view: NSView, _ done: @escaping (Double) -> Void) {
        let w = FrameWaiter()
        w.done = done
        live.insert(w)
        let l = view.displayLink(target: w, selector: #selector(tick(_:)))
        w.link = l
        l.add(to: .main, forMode: .common)
    }

    @objc private func tick(_ l: CADisplayLink) {
        l.invalidate()
        link = nil
        let t = Measure.now()
        done?(t)
        done = nil
        FrameWaiter.live.remove(self)
    }
}

/// ページめくりの対象（モードごとのビューが登録する）
protocol PageFlipTarget: AnyObject {
    /// 次のページへ進め、表示されたら完了を呼ぶ（work: 主スレッドの仕事 ms、frame: 次の刻みまで ms、hit: 先読み済みか）
    func flipNext(_ done: @escaping (_ workMs: Double, _ frameMs: Double, _ hit: Bool, _ note: String) -> Void)
}

/// アプリ内のタイマーで自動に連続してページをめくる（合成のキー・マウスのイベントは使わない）
final class Flipper {
    static let shared = Flipper()
    weak var target: PageFlipTarget?
    private var scheduled = false
    private var results: [(Double, Double, Bool)] = []

    func scheduleIfNeeded() {
        let c = Config.shared
        guard Measure.enabled, c.flipAfter > 0, !scheduled, target != nil else { return }
        scheduled = true
        Measure.log("flip_schedule after_s=\(c.flipAfter) n=\(c.flips) interval_ms=\(c.flipIntervalMs)")
        DispatchQueue.main.asyncAfter(deadline: .now() + c.flipAfter) { self.step(0) }
    }

    private func step(_ i: Int) {
        let c = Config.shared
        guard i < c.flips, let t = target else { return finish() }
        t.flipNext { work, frame, hit, note in
            self.results.append((work, frame, hit))
            Measure.log(String(format: "flip i=%d work_ms=%.2f frame_ms=%.2f hit=%d %@", i, work, frame, hit ? 1 : 0, note))
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(c.flipIntervalMs)) { self.step(i + 1) }
        }
    }

    private func finish() {
        func pct(_ a: [Double], _ p: Double) -> Double {
            guard !a.isEmpty else { return .nan }
            let s = a.sorted()
            return s[min(s.count - 1, Int((Double(s.count - 1) * p).rounded()))]
        }
        let work = results.map { $0.0 }, frame = results.map { $0.1 }
        let hits = results.filter { $0.2 }.count
        Measure.log(String(format: "flip_summary n=%d hits=%d work_med=%.2f work_p95=%.2f work_max=%.2f frame_med=%.2f frame_p95=%.2f frame_max=%.2f",
                           results.count, hits, pct(work, 0.5), pct(work, 0.95), work.max() ?? .nan,
                           pct(frame, 0.5), pct(frame, 0.95), frame.max() ?? .nan))
        Measure.log("flips_done")
    }
}

/// 窓の設定（計測中は前面に出すが、作業中のアプリからフォーカスは奪わない）と、空の窓の最初の描画の検出
struct WindowProbe: NSViewRepresentable {
    let reportFirstDraw: Bool
    func makeNSView(context: Context) -> ProbeView {
        let v = ProbeView()
        v.reportFirstDraw = reportFirstDraw
        return v
    }
    func updateNSView(_ nsView: ProbeView, context: Context) {}
}

final class ProbeView: NSView {
    var reportFirstDraw = false
    private var drew = false

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard let w = window else { return }
        if Measure.enabled {
            // 他の窓に隠れると WebKit・表示の刻みが間引かれるため、計測中だけ最前面に浮かべる（アクティブにはしない）
            w.level = .floating
            w.orderFrontRegardless()
        }
        Measure.log("window_id=\(w.windowNumber)")
    }

    override func draw(_ dirtyRect: NSRect) {
        guard reportFirstDraw, !drew else { return }
        drew = true
        let t = Measure.now()
        DispatchQueue.main.async {
            FrameWaiter.next(on: self) { f in Measure.reportFirst(drawAt: t, frameAt: f) }
        }
    }
}
