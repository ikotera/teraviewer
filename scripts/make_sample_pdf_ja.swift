// 確認・計測用: macOS の標準の仕組み（Core Text ＋ Quartz の PDF）で、フォントを埋め込んだ日本語の PDF を作る（S8）。
// 横書きと縦書き（右の列から左へ）のページを交互に置く。フォントはヒラギノ明朝（OS 付属。PDF にはサブセットで埋め込まれる）。
// 文章は夏目漱石「吾輩は猫である」の冒頭（著作権消滅）。リポジトリには PDF を置かない。
//
//   swift scripts/make_sample_pdf_ja.swift <出力.pdf> [ページ数=20]
import CoreText
import Foundation
import CoreGraphics

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write("使い方: swift make_sample_pdf_ja.swift <出力.pdf> [ページ数]\n".data(using: .utf8)!)
    exit(2)
}
let out = URL(fileURLWithPath: args[1])
let pages = args.count >= 3 ? max(1, Int(args[2]) ?? 20) : 20

let neko = """
吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。吾輩はここで始めて人間というものを見た。しかもあとで聞くとそれは書生という人間中で一番獰悪な種族であったそうだ。この書生というのは時々我々を捕えて煮て食うという話である。しかしその当時は何という考もなかったから別段恐しいとも思わなかった。ただ彼の掌に載せられてスーと持ち上げられた時何だかフワフワした感じがあったばかりである。掌の上で少し落ちついて書生の顔を見たのがいわゆる人間というものの見始であろう。
"""

var box = CGRect(x: 0, y: 0, width: 595, height: 842)
let info: [CFString: Any] = [kCGPDFContextTitle: "埋め込みフォントの日本語の見本", kCGPDFContextCreator: "teraviewer S8"]
guard let ctx = CGContext(out as CFURL, mediaBox: &box, info as CFDictionary) else {
    FileHandle.standardError.write("PDF を作れない\n".data(using: .utf8)!)
    exit(1)
}
let font = CTFontCreateWithName("HiraMinProN-W3" as CFString, 14, nil)
let head = CTFontCreateWithName("HiraMinProN-W6" as CFString, 20, nil)

for i in 0..<pages {
    ctx.beginPDFPage(nil)
    let vertical = i % 2 == 1
    let title = vertical ? "第\(i + 1)ページ　縦書き" : "第\(i + 1)ページ　横書き"
    let s = NSMutableAttributedString(string: title + "\n", attributes: [
        kCTFontAttributeName as NSAttributedString.Key: head,
        kCTVerticalFormsAttributeName as NSAttributedString.Key: vertical,
    ])
    s.append(NSAttributedString(string: neko + neko, attributes: [
        kCTFontAttributeName as NSAttributedString.Key: font,
        kCTVerticalFormsAttributeName as NSAttributedString.Key: vertical,
    ]))
    let setter = CTFramesetterCreateWithAttributedString(s)
    let path = CGPath(rect: CGRect(x: 60, y: 70, width: 475, height: 700), transform: nil)
    var attrs: [CFString: Any] = [:]
    if vertical {
        attrs[kCTFrameProgressionAttributeName] = NSNumber(value: CTFrameProgression.rightToLeft.rawValue)
    }
    let frame = CTFramesetterCreateFrame(setter, CFRange(location: 0, length: 0), path, attrs as CFDictionary)
    CTFrameDraw(frame, ctx)
    ctx.endPDFPage()
}
ctx.closePDF()
print("\(out.path): \(pages) ページ")
