// リリースビルドで端末の窓を出さない（Windows）。macOS には影響しない
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tv_app::run();
}
