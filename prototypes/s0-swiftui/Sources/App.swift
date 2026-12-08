// S0 の試作: SwiftUI のアプリの入口。モードは引数 --mode empty|epub|image|pdf で選ぶ。
import AppKit
import SwiftUI

enum Mode: String {
    case empty, epub, image, pdf
}

/// 起動時の設定（引数と環境変数）
struct Config {
    static let shared = Config()
    let mode: Mode
    let assets: URL
    /// 最初の描画のあと、自動のページめくりを始めるまでの秒（0 なら行わない）
    let flipAfter: Double
    let flips: Int
    let flipIntervalMs: Int
    /// 画像の復号: "fit"（窓の画素の大きさに縮小）または "full"（原寸）
    let imageDecode: String
    /// 画像の先読みのキャッシュの枚数（表示中を含む）
    let imageCache: Int
    /// 最初に出すページ（画面の確認用。0 始まり）
    let startPage: Int

    init() {
        let args = CommandLine.arguments
        func arg(_ name: String) -> String? {
            guard let i = args.firstIndex(of: name), i + 1 < args.count else { return nil }
            return args[i + 1]
        }
        let env = ProcessInfo.processInfo.environment
        mode = Mode(rawValue: arg("--mode") ?? "empty") ?? .empty
        if let a = arg("--assets") {
            assets = URL(fileURLWithPath: a, isDirectory: true)
        } else {
            // build/S0SwiftUI.app/Contents/MacOS/S0SwiftUI → prototypes/s0-swiftui/assets
            let exe = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath()
            assets = exe.deletingLastPathComponent().appendingPathComponent("../../../../assets").standardizedFileURL
        }
        flipAfter = Double(env["TV_FLIP_AFTER"] ?? "") ?? 0
        flips = Int(env["TV_FLIPS"] ?? "") ?? 30
        flipIntervalMs = Int(env["TV_FLIP_INTERVAL_MS"] ?? "") ?? 300
        imageDecode = env["TV_IMAGE_DECODE"] ?? "fit"
        imageCache = max(1, Int(env["TV_IMAGE_CACHE"] ?? "") ?? 4)
        startPage = max(0, Int(env["TV_START_PAGE"] ?? "") ?? 0)
    }
}

@main
struct S0App: App {
    var body: some Scene {
        WindowGroup("teraviewer S0 SwiftUI – \(Config.shared.mode.rawValue)") {
            RootView()
                .frame(minWidth: 600, minHeight: 400)
        }
        .defaultSize(width: 1200, height: 800)
    }
}

struct RootView: View {
    var body: some View {
        ZStack(alignment: .bottomLeading) {
            switch Config.shared.mode {
            case .empty:
                Color(nsColor: .windowBackgroundColor)
            case .epub:
                EpubView()
            case .image:
                ImagePagesView()
            case .pdf:
                PdfPagesView()
            }
            // 版は常に表示する（AGENTS.md）。Rust の静的ライブラリから受け取る
            Text(RustCore.version)
                .font(.caption2)
                .foregroundStyle(.secondary)
                .padding(4)
                .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 4))
                .padding(6)
            // 空の窓の最初の描画を捉える 1 点の NSView（他のモードは各ビューが自分で捉える）
            WindowProbe(reportFirstDraw: Config.shared.mode == .empty)
                .frame(width: 1, height: 1)
        }
    }
}
