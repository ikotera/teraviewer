// 4K の JPEG・HEIC の表示（ImageIO で復号し、CALayer の contents に置く）。
// 復号は主スレッドの外で行い、先読みのキャッシュ（枚数の上限つき）から 1 フレームで出す。
import AppKit
import ImageIO
import SwiftUI

struct ImagePagesView: NSViewRepresentable {
    func makeNSView(context: Context) -> ImagePagesNSView { ImagePagesNSView() }
    func updateNSView(_ nsView: ImagePagesNSView, context: Context) {}
}

final class ImagePagesNSView: NSView, PageFlipTarget {
    private let decodeQueue = DispatchQueue(label: "s0.decode", qos: .userInitiated)
    private var files: [URL] = []
    private var cache: [Int: CGImage] = [:]   // 主スレッドだけで触る
    private var inFlight = Set<Int>()
    private var cur = Config.shared.startPage
    private var maxPixel = 2400
    private var started = false

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer = CALayer()
        layer?.backgroundColor = NSColor.black.cgColor
        layer?.contentsGravity = .resizeAspect
        let dir = Config.shared.assets.appendingPathComponent("generated")
        files = ((try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)) ?? [])
            .filter { ["jpg", "heic"].contains($0.pathExtension.lowercased()) }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        Flipper.shared.target = self
    }

    required init?(coder: NSCoder) { fatalError() }

    override var wantsUpdateLayer: Bool { true }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil, !started else { return }
        started = true
        let scale = window?.backingScaleFactor ?? 2
        // 窓の画素の大きさ（1200×800 pt の Retina なら 2400×1600 px）を上限に縮小して復号する
        maxPixel = Int(max(bounds.width, bounds.height, 1200) * scale)
        Measure.log("image_files n=\(files.count) decode=\(Config.shared.imageDecode) max_pixel=\(maxPixel) cache=\(Config.shared.imageCache)")
        guard !files.isEmpty else { return }
        cur = cur % files.count
        decode(cur) { [weak self] img, ms in
            guard let self else { return }
            self.cache[self.cur] = img
            let t = Measure.now()
            self.show(img)
            FrameWaiter.next(on: self) { f in
                Measure.reportFirst(drawAt: t, frameAt: f, extra: String(format: "decode_ms=%.1f size=%dx%d", ms, img.width, img.height))
            }
            self.prefetch()
        }
    }

    private func decode(_ i: Int, _ done: @escaping (CGImage, Double) -> Void) {
        let url = files[i % files.count]
        let full = Config.shared.imageDecode == "full"
        let maxPixel = self.maxPixel
        inFlight.insert(i)
        decodeQueue.async {
            let t0 = Measure.mono()
            guard let data = RustCore.readFile(url),
                  let src = CGImageSourceCreateWithData(data as CFData, nil) else { return }
            let img: CGImage?
            if full {
                img = CGImageSourceCreateImageAtIndex(src, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
            } else {
                img = CGImageSourceCreateThumbnailAtIndex(src, 0, [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceShouldCacheImmediately: true,
                    kCGImageSourceThumbnailMaxPixelSize: maxPixel,
                ] as CFDictionary)
            }
            let ms = (Measure.mono() - t0) * 1000
            guard let img else { return }
            DispatchQueue.main.async {
                self.inFlight.remove(i)
                done(img, ms)
            }
        }
    }

    private func show(_ img: CGImage) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer?.contents = img
        CATransaction.commit()
    }

    /// 表示中の次の (cache-2) 枚と前の 1 枚を先読みし、それ以外を捨てる
    private func prefetch() {
        let n = files.count
        let ahead = max(0, Config.shared.imageCache - 2)
        var want = Set([cur % n, (cur + n - 1) % n])
        if ahead > 0 { for k in 1...ahead { want.insert((cur + k) % n) } }
        for k in cache.keys where !want.contains(k) { cache.removeValue(forKey: k) }
        for k in want where cache[k] == nil && !inFlight.contains(k) {
            decode(k) { [weak self] img, _ in
                guard let self else { return }
                if want.contains(k) { self.cache[k] = img }
            }
        }
    }

    func flipNext(_ done: @escaping (Double, Double, Bool, String) -> Void) {
        let n = files.count
        cur = (cur + 1) % n
        let t0 = Measure.now()
        if let img = cache[cur] {
            show(img)
            CATransaction.flush()
            let t1 = Measure.now()
            FrameWaiter.next(on: self) { f in
                done((t1 - t0) * 1000, (f - t0) * 1000, true, "page=\(self.cur)")
            }
            prefetch()
        } else {
            // 先読みが間に合わなかった: 復号を待って出す
            let page = cur
            decode(page) { [weak self] img, ms in
                guard let self else { return }
                self.cache[page] = img
                self.show(img)
                let t1 = Measure.now()
                FrameWaiter.next(on: self) { f in
                    done((t1 - t0) * 1000, (f - t0) * 1000, false, String(format: "page=%d miss_decode_ms=%.1f", page, ms))
                }
                self.prefetch()
            }
        }
    }
}
