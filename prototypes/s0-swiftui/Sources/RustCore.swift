// Rust の静的ライブラリ（rust/、素の C ABI）の薄い包み。ヘッダは rust/include/tvbridge.h
import Foundation

enum RustCore {
    static let version: String = String(cString: tv_version())

    /// ファイルを読み取り専用で全部読む（Rust 側で上限を確かめる）
    static func readFile(_ url: URL) -> Data? {
        let b = url.path.withCString { tv_read_file($0) }
        guard b.err == 0, let p = b.ptr else { return nil }
        // Rust の確保した領域を Data に移し、解放は Rust に任せる
        return Data(bytesNoCopy: p, count: Int(b.len), deallocator: .custom { _, _ in tv_bytes_free(b) })
    }
}
