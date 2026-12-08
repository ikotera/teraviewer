// S0 の見本の素材を作る（macOS 標準の CoreGraphics・CoreText・ImageIO だけを使う）。
// - 4K（3840x2160）の画像の元 PNG を 6 枚（make_assets.sh が sips で JPEG・HEIC に変える）
// - PDF（A4・10 ページ。日本語の本文＋図形＋埋め込み画像）
// 使い方: gen_assets <出力フォルダ> <本文のテキスト>
import AppKit
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
guard args.count >= 3 else {
    FileHandle.standardError.write("usage: gen_assets <outdir> <text>\n".data(using: .utf8)!)
    exit(2)
}
let outDir = URL(fileURLWithPath: args[1], isDirectory: true)
let text = (try? String(contentsOfFile: args[2], encoding: .utf8)) ?? "見本"
try? FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)

// 決まった乱数（毎回同じ素材にする）
struct LCG {
    var s: UInt64
    mutating func next() -> UInt64 { s = s &* 6364136223846793005 &+ 1442695040888963407; return s >> 33 }
}

func drawText(_ s: String, in ctx: CGContext, at p: CGPoint, size: CGFloat, color: CGColor) {
    let font = CTFontCreateWithName("HiraginoSans-W6" as CFString, size, nil)
    let attr = NSAttributedString(string: s, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = p
    CTLineDraw(line, ctx)
}

// --- 4K の画像 ---
let W = 3840, H = 2160
for page in 1...6 {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    guard let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0,
                              space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { exit(1) }
    let hue = CGFloat(page) / 6.0
    let c1 = NSColor(hue: hue, saturation: 0.6, brightness: 0.9, alpha: 1).cgColor
    let c2 = NSColor(hue: fmod(hue + 0.4, 1), saturation: 0.7, brightness: 0.35, alpha: 1).cgColor
    let grad = CGGradient(colorsSpace: cs, colors: [c1, c2] as CFArray, locations: [0, 1])!
    ctx.drawLinearGradient(grad, start: .zero, end: CGPoint(x: W, y: H), options: [])
    var rng = LCG(s: UInt64(page) * 7919)
    // 円と線（写真らしい複雑さの代わり）
    for _ in 0..<400 {
        let x = CGFloat(rng.next() % UInt64(W)), y = CGFloat(rng.next() % UInt64(H))
        let r = CGFloat(rng.next() % 220) + 10
        ctx.setFillColor(NSColor(hue: CGFloat(rng.next() % 100) / 100, saturation: 0.5, brightness: 0.8, alpha: 0.35).cgColor)
        ctx.fillEllipse(in: CGRect(x: x, y: y, width: r, height: r))
    }
    // 画素ごとの雑音（JPEG・HEIC の大きさを実際の写真に近づける）
    if let data = ctx.data {
        let p = data.bindMemory(to: UInt8.self, capacity: ctx.bytesPerRow * H)
        for y in 0..<H {
            let row = p + y * ctx.bytesPerRow
            for x in 0..<W {
                let n = Int(rng.next() % 41) - 20
                for c in 0..<3 {
                    let v = Int(row[x * 4 + c]) + n
                    row[x * 4 + c] = UInt8(max(0, min(255, v)))
                }
            }
        }
    }
    drawText("teraviewer S0  page \(page) / 6", in: ctx, at: CGPoint(x: 160, y: 200), size: 180, color: .white)
    drawText("3840 × 2160  見本の画像（自動生成）", in: ctx, at: CGPoint(x: 160, y: 60), size: 90, color: .white)
    let img = ctx.makeImage()!
    let url = outDir.appendingPathComponent(String(format: "src_%02d.png", page))
    let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, img, nil)
    CGImageDestinationFinalize(dest)
    print("wrote \(url.lastPathComponent)")
}

// --- PDF（A4、10 ページ） ---
let pdfURL = outDir.appendingPathComponent("sample.pdf")
var box = CGRect(x: 0, y: 0, width: 595, height: 842)
let pdfInfo: [CFString: Any] = [kCGPDFContextTitle: "teraviewer S0 sample", kCGPDFContextCreator: "gen_assets.swift"]
guard let pdf = CGContext(pdfURL as CFURL, mediaBox: &box, pdfInfo as CFDictionary) else { exit(1) }
let paras = text.components(separatedBy: "\n").filter { !$0.isEmpty }
let bodyFont = CTFontCreateWithName("HiraMinProN-W3" as CFString, 11, nil)
var cursor = 0
// 本文を縦に流さず、横書きでページに詰める（PDF の描画の負荷を見るための見本）
let full = NSAttributedString(string: paras.joined(separator: "\n"), attributes: [
    NSAttributedString.Key(kCTFontAttributeName as String): bodyFont,
])
let framesetter = CTFramesetterCreateWithAttributedString(full)
let thumbSrc = CGImageSourceCreateWithURL(outDir.appendingPathComponent("src_01.png") as CFURL, nil)!
let thumb = CGImageSourceCreateThumbnailAtIndex(thumbSrc, 0, [
    kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: 1200,
] as CFDictionary)!
for page in 1...10 {
    pdf.beginPDFPage(nil)
    pdf.setFillColor(NSColor(hue: CGFloat(page) / 10, saturation: 0.25, brightness: 0.95, alpha: 1).cgColor)
    pdf.fill(CGRect(x: 40, y: 760, width: 515, height: 50))
    drawText("teraviewer S0 見本の PDF  \(page) / 10", in: pdf, at: CGPoint(x: 52, y: 778), size: 18, color: .black)
    if page % 3 == 1 {
        pdf.draw(thumb, in: CGRect(x: 40, y: 470, width: 515, height: 290))
    }
    // ベクターの図形
    for i in 0..<30 {
        pdf.setStrokeColor(NSColor(hue: CGFloat(i) / 30, saturation: 0.8, brightness: 0.7, alpha: 1).cgColor)
        pdf.setLineWidth(0.7)
        pdf.strokeEllipse(in: CGRect(x: CGFloat(420 + i), y: CGFloat(60 + i), width: CGFloat(120 - 2 * i), height: 80))
    }
    let textTop: CGFloat = page % 3 == 1 ? 455 : 745
    let path = CGPath(rect: CGRect(x: 50, y: 160, width: 495, height: textTop - 160), transform: nil)
    let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: cursor, length: 0), path, nil)
    CTFrameDraw(frame, pdf)
    let vis = CTFrameGetVisibleStringRange(frame)
    cursor += vis.length
    if cursor >= full.length { cursor = 0 }
    pdf.endPDFPage()
}
pdf.closePDF()
print("wrote sample.pdf")
