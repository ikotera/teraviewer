// S0 の見本の画像（4K の JPEG）と PDF を、macOS の標準の仕組み（CoreGraphics・ImageIO・CoreText）で作る。
// 使い方: swift scripts/make_media.swift <出力先ディレクトリ> <画像の枚数> <PDF に流す本文の UTF-8 テキスト>
// HEIC は、作った JPEG から sips で変換する（scripts/make_samples.sh）。
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
let outDir = URL(fileURLWithPath: args[1])
let count = Int(args[2]) ?? 12
let bodyText = (try? String(contentsOfFile: args[3], encoding: .utf8)) ?? "見本"
try? FileManager.default.createDirectory(at: outDir.appendingPathComponent("images"), withIntermediateDirectories: true)

// 擬似乱数（再現できるように固定の種）
var seed: UInt64 = 0x5EED
func rnd() -> Double {
    seed = seed &* 6364136223846793005 &+ 1442695040888963407
    return Double(seed >> 11) / Double(1 << 53)
}

let W = 3840, H = 2160
let cs = CGColorSpace(name: CGColorSpace.sRGB)!
for i in 1...count {
    let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    // 背景のグラデーション
    let h0 = rnd()
    let g = CGGradient(colorsSpace: cs, colors: [
        CGColor(red: h0, green: 0.4, blue: 1 - h0, alpha: 1),
        CGColor(red: 1 - h0, green: 0.8 * rnd(), blue: 0.3, alpha: 1),
    ] as CFArray, locations: [0, 1])!
    ctx.drawLinearGradient(g, start: .zero, end: CGPoint(x: W, y: H), options: [])
    // 写真らしい情報量を出すため、半透明の円を多数と細かい点を描く（JPEG の大きさを実物に近づける）
    for _ in 0..<600 {
        ctx.setFillColor(CGColor(red: rnd(), green: rnd(), blue: rnd(), alpha: 0.25))
        let r = 20 + rnd() * 300
        ctx.fillEllipse(in: CGRect(x: rnd() * Double(W), y: rnd() * Double(H), width: r, height: r))
    }
    for _ in 0..<120_000 {
        let v = rnd()
        ctx.setFillColor(CGColor(red: v, green: v, blue: v, alpha: 0.35))
        ctx.fill(CGRect(x: rnd() * Double(W), y: rnd() * Double(H), width: 3, height: 3))
    }
    // ページ番号
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 600, nil)
    let attr = NSAttributedString(string: "\(i)", attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(red: 1, green: 1, blue: 1, alpha: 0.9),
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: 200, y: 300)
    CTLineDraw(line, ctx)

    let img = ctx.makeImage()!
    let url = outDir.appendingPathComponent(String(format: "images/page%02d.jpg", i))
    let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, img, [kCGImageDestinationLossyCompressionQuality: 0.85] as CFDictionary)
    CGImageDestinationFinalize(dest)
}

// PDF（A4、本文を横書きで流し込み、各ページに図形も描く）
let pdfURL = outDir.appendingPathComponent("sample.pdf")
var mediaBox = CGRect(x: 0, y: 0, width: 595, height: 842)
let pdf = CGContext(pdfURL as CFURL, mediaBox: &mediaBox, [
    kCGPDFContextTitle: "teraviewer S0 sample",
    kCGPDFContextCreator: "make_media.swift",
] as CFDictionary)!
let pfont = CTFontCreateWithName("HiraMinProN-W3" as CFString, 11, nil)
let text = String(repeating: bodyText + "\n", count: 2)
let attrText = NSAttributedString(string: text, attributes: [
    NSAttributedString.Key(kCTFontAttributeName as String): pfont,
])
let setter = CTFramesetterCreateWithAttributedString(attrText)
var start = 0
var page = 0
while start < attrText.length && page < 30 {
    page += 1
    pdf.beginPDFPage(nil)
    // 図形（ベクター）
    pdf.setStrokeColor(CGColor(red: 0.2, green: 0.3, blue: 0.8, alpha: 1))
    pdf.setLineWidth(1)
    for k in 0..<40 {
        let y = 60.0 + Double(k) * 2
        pdf.move(to: CGPoint(x: 50, y: y))
        pdf.addCurve(to: CGPoint(x: 545, y: y), control1: CGPoint(x: 200, y: y + 30 * sin(Double(k))), control2: CGPoint(x: 400, y: y - 30))
    }
    pdf.strokePath()
    let path = CGPath(rect: CGRect(x: 50, y: 160, width: 495, height: 630), transform: nil)
    let frame = CTFramesetterCreateFrame(setter, CFRange(location: start, length: 0), path, nil)
    CTFrameDraw(frame, pdf)
    let vis = CTFrameGetVisibleStringRange(frame)
    start += max(vis.length, 1)
    let foot = CTLineCreateWithAttributedString(NSAttributedString(string: "- \(page) -", attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): pfont,
    ]))
    pdf.textPosition = CGPoint(x: 280, y: 30)
    CTLineDraw(foot, pdf)
    pdf.endPDFPage()
}
pdf.closePDF()
print("images=\(count) pdf_pages=\(page)")
