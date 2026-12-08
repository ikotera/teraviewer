#!/bin/bash
# UniFFI 版のクリーンビルドの時間を測る（cargo -j 4 → バインディング生成 → swiftc）
set -euo pipefail
cd "$(dirname "$0")"
# build-dir（~/.cargo/config.toml）の中間成果物も消すため cargo clean を使う
cargo clean
rm -rf generated
py() { python3 -c 'import time;print(time.time())'; }
t0=$(py)
cargo build --release -j 4 --lib
t1=$(py)
cargo run --release -j 4 --features cli --bin uniffi-bindgen -- generate --library target/release/libtvbridge_uniffi.dylib --language swift --out-dir generated
# 生成の道具の分（cli）を外したライブラリに戻す（増分のビルド）
cargo build --release -j 4 --lib
t2=$(py)
# 生成された modulemap を swiftc に渡す（Xcode を使わない場合の手順）
mv generated/tvbridge_uniffiFFI.modulemap generated/module.modulemap
swiftc -O -swift-version 5 -target arm64-apple-macos14.0 -I generated -Xcc -fmodule-map-file=generated/module.modulemap \
  generated/tvbridge_uniffi.swift swift/main.swift -L target/release -ltvbridge_uniffi -o target/uniffi_demo
t3=$(py)
./target/uniffi_demo build.sh
python3 -c "import sys;a,b,c,d=map(float,sys.argv[1:]);print(f'uniffi_build cargo_lib={b-a:.1f}s bindgen(tool build+run, lib relink)={c-b:.1f}s swiftc={d-c:.1f}s total={d-a:.1f}s')" "$t0" "$t1" "$t2" "$t3"
ls -l target/release/libtvbridge_uniffi.a target/uniffi_demo
echo "deps(lib):  $(cargo tree -e normal --prefix none | sort -u | wc -l)"
echo "deps(cli):  $(cargo tree -e normal --features cli --prefix none | sort -u | wc -l)"
