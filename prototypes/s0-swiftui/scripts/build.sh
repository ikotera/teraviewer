#!/bin/bash
# S0 SwiftUI 試作のビルド: Rust の静的ライブラリ（cargo, -j 4）→ swiftc → .app を組み立て → ad-hoc 署名。
# 使い方: scripts/build.sh [--clean]
set -euo pipefail
cd "$(dirname "$0")/.."
APP=build/S0SwiftUI.app
if [[ "${1:-}" == "--clean" ]]; then
  # ~/.cargo/config.toml の build-dir（中間成果物の共有の置き場）も消すため、rm ではなく cargo clean を使う
  cargo clean --manifest-path rust/Cargo.toml
  rm -rf build
fi
t0=$(python3 -c 'import time;print(time.time())')
cargo build --release -j 4 --manifest-path rust/Cargo.toml
t1=$(python3 -c 'import time;print(time.time())')
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
swiftc -O -swift-version 5 -parse-as-library -target arm64-apple-macos14.0 \
  -import-objc-header rust/include/tvbridge.h \
  Sources/*.swift \
  -L rust/target/release -ltvbridge \
  -o "$APP/Contents/MacOS/S0SwiftUI"
t2=$(python3 -c 'import time;print(time.time())')
cp Resources/reader.js "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>S0SwiftUI</string>
  <key>CFBundleIdentifier</key><string>com.ikotera.teraviewer.s0-swiftui</string>
  <key>CFBundleName</key><string>teraviewer S0 SwiftUI</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST
codesign --force -s - "$APP" 2>/dev/null
t3=$(python3 -c 'import time;print(time.time())')
python3 -c "import sys;a,b,c,d=map(float,sys.argv[1:]);print(f'build_time cargo={b-a:.1f}s swiftc={c-b:.1f}s bundle={d-c:.1f}s total={d-a:.1f}s')" "$t0" "$t1" "$t2" "$t3"
ls -l "$APP/Contents/MacOS/S0SwiftUI"
du -sk "$APP"
