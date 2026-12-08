// 指定した PID が持つ画面上の窓の番号（CGWindowID）を出す。`screencapture -l <番号>` で自分の窓だけを撮るために使う。
// 使い方: swiftc -O scripts/winid.swift -o <出力> してから `<出力> <pid>`
// 出力（1 行 1 窓）: 番号 幅x高さ layer=層 onscreen=真偽 x=左 y=上 name=題名（題名は画面収録の許可があるときだけ）
// 出自: prototypes/s0-tauri/scripts/winid.swift（位置と題名を足した）
import CoreGraphics
import Foundation

let pid = Int32(CommandLine.arguments[1]) ?? 0
let list = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
    let num = w[kCGWindowNumber as String] as? Int ?? 0
    let layer = w[kCGWindowLayer as String] as? Int ?? 0
    let b = w[kCGWindowBounds as String] as? [String: Double] ?? [:]
    let onscreen = w[kCGWindowIsOnscreen as String] as? Bool ?? false
    let name = w[kCGWindowName as String] as? String ?? ""
    print(num, "\(Int(b["Width"] ?? 0))x\(Int(b["Height"] ?? 0))", "layer=\(layer)", "onscreen=\(onscreen)",
          "x=\(Int(b["X"] ?? 0))", "y=\(Int(b["Y"] ?? 0))", "name=\(name)")
}
