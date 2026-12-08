# テストの見本

| ファイル | 中身 | 作り方 |
|---|---|---|
| `sample.rar` | 24×16 の単色の PNG 3 枚（`p1.png`・`p2.png`・`sub/p10.png`）と `readme.txt`。RAR 5 形式、475 バイト | Python で PNG を書き、`rar a -r -m5 sample.rar p2.png sub/p10.png p1.png readme.txt`（RAR 7.12、2026-12-09） |

ほかの素材（JPEG・PNG・zip・壊れた zip・zip 爆弾）はテストの中で作る（`src/testutil.rs`）。
