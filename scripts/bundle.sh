#!/bin/bash
# teraviewer.app を作り、必要なら /Applications に入れる（PLAN §8.11、docs/steps/S5.md）。
#
#   scripts/bundle.sh                 # dist/teraviewer.app を作る（リリースビルド → PDFium の同梱 → 署名 → 検証）
#   scripts/bundle.sh --install       # 作った後、テスト（cargo test -j 4 と -p tv-app）が通ったときだけ
#                                     # /Applications/teraviewer.app を置き換える（起動中なら中止する）
#   scripts/bundle.sh --install --skip-tests   # テストを省く（直前に通したとき）
#
# 版は Cargo.toml の [workspace.package] version（唯一の正本）から取り、Info.plist に流し込む。
# 署名: キーチェーンに「Apple Development」等のコード署名の証明書があればそれで、無ければアドホック（-）。
#       TERAVIEWER_SIGN_IDENTITY で指定できる（`-` でアドホック）。この Mac で使うためのもので、公証はしない。
# 出自: dotfiles/shared-references/dev/templates/scripts/bundle.sh を teraviewer（Tauri 2・PDFium の同梱）向けに変えた。
set -euo pipefail

cd "$(dirname "$0")/.."

NAME="teraviewer"
BUNDLE_ID="com.ikotera.teraviewer"
GUI_CRATE="tv-app"
ICON_SYMBOLS=(books.vertical.fill)
MIN_MACOS=11.0
CATEGORY=public.app-category.books
JOBS=${CARGO_JOBS:-4}

install=0
skip_tests=0
for a in "$@"; do
  case $a in
    --install) install=1 ;;
    --skip-tests) skip_tests=1 ;;
    *) echo "知らない引数: $a" >&2; exit 2 ;;
  esac
done

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
APP=dist/$NAME.app

if [[ $install == 1 && $skip_tests == 0 ]]; then
  echo "==> テスト（入れ替えはテストが通ったときだけ）"
  cargo test -j "$JOBS" --quiet
  cargo test -j "$JOBS" --quiet -p "$GUI_CRATE"
fi

PDFIUM=vendor/pdfium
NOTICES=THIRD_PARTY_NOTICES.md
scripts/fetch_pdfium.sh
for license in "$NOTICES" "$PDFIUM/LICENSE" "$PDFIUM/licenses/pdfium.txt"; do
  [[ -s $license ]] || { echo "ライセンス表記が無い: $license" >&2; exit 1; }
done

echo "==> $NAME $VERSION をビルド（リリース）"
cargo build -j "$JOBS" --locked --release -p "$GUI_CRATE"
BIN=target/release/$NAME
[[ -x $BIN ]] || { echo "実行ファイルが無い: $BIN" >&2; exit 1; }

echo "==> $APP を作る"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
# PDFium と配布物付属の許諾原文は一式を同梱し、表記を置いてから署名する。
cp "$PDFIUM/lib/libpdfium.dylib" "$APP/Contents/Frameworks/libpdfium.dylib"
cp "$NOTICES" "$APP/Contents/Resources/"
cp "$PDFIUM/LICENSE" "$APP/Contents/Resources/PDFium-LICENSE.txt"
cp -R "$PDFIUM/licenses" "$APP/Contents/Resources/PDFium-Licenses"

# アイコン: scripts/make_icon.swift で描いた PNG から icns を作る
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ICONSET=$work/AppIcon.iconset
mkdir -p "$ICONSET"
swift scripts/make_icon.swift "$work/src.png" "${ICON_SYMBOLS[@]}"
for s in 16 32 128 256 512; do
  sips -z $s $s "$work/src.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$work/src.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat >"$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string></array>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>$MIN_MACOS</string>
  <key>LSApplicationCategoryType</key><string>$CATEGORY</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSRequiresAquaSystemAppearance</key><false/>
</dict>
</plist>
PLIST

# 署名の ID: 指定 → キーチェーンの Apple Development / Developer ID → アドホック
identity=${TERAVIEWER_SIGN_IDENTITY:-}
if [[ -z $identity ]]; then
  ids=$(security find-identity -v -p codesigning 2>/dev/null || true)
  identity=$(awk '/"(Apple Development|Developer ID Application|Mac Developer)/ && !seen { print $2; seen = 1 }' <<<"$ids")
fi
identity=${identity:--}
# macOS 標準には timeout が無い（GitHub Actions のランナーなど）。あれば時間を区切り、無ければそのまま実行する
if command -v timeout >/dev/null 2>&1; then TO=(timeout 120); else TO=(); fi
sign() {
  # 鍵の利用の許可を聞かれて止まらないように時間を区切る
  ${TO[@]+"${TO[@]}"} codesign --force --timestamp=none --sign "$1" "$APP/Contents/Frameworks/libpdfium.dylib" &&
    ${TO[@]+"${TO[@]}"} codesign --force --timestamp=none --sign "$1" "$APP"
}
if [[ $identity != - ]] && ! sign "$identity"; then
  echo "注意: 証明書（$identity）で署名できなかったので、アドホックで署名する" >&2
  identity=-
fi
[[ $identity == - ]] && sign -
codesign --verify --deep --strict --verbose=2 "$APP"
sig_info=$(codesign -dvv "$APP" 2>&1 || true)
kind=$(awk -F= '/^Authority=/ && !seen { print $2; seen = 1 }' <<<"$sig_info")
echo "==> 作成: ${APP}（$(du -sh "$APP" | cut -f1)、版 ${VERSION}、署名: ${kind:-アドホック}）"

if [[ $install == 1 ]]; then
  DEST=/Applications/$NAME.app
  # ビルド中に起動された場合も利用者のアプリを終了しない。
  if pgrep -x "$NAME" >/dev/null; then
    echo "${NAME} が起動中のため入れ替えを中止しました" >&2
    exit 1
  fi
  rm -rf "$DEST"
  ditto "$APP" "$DEST"
  codesign --verify --deep --strict "$DEST"
  # Launchpad・Spotlight にすぐ出るよう、Launch Services に登録し直す
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"
  echo "==> インストール: ${DEST}（版 ${VERSION}）"
fi
