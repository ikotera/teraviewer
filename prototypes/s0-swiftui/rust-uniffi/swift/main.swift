// UniFFI の生成物を swiftc でつなぐ確認用の小さな CLI
import Foundation
print(tvVersion())
let d = try tvReadFile(path: CommandLine.arguments[1])
print("read \(d.count) bytes")
