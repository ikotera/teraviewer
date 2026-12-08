#!/usr/bin/env python3
"""青空文庫の注記つきテキスト（UTF-8）から、縦書き・ルビの EPUB 3 を作る（S0 の見本用）。

使い方: python3 -I scripts/make_epub.py <rashomon_utf8.txt> <出力先ディレクトリ>
出力: <出力先>/rashomon.epub と、展開した <出力先>/rashomon/ （確認用）
"""
import html
import re
import sys
import zipfile
from pathlib import Path

src, out = Path(sys.argv[1]), Path(sys.argv[2])
text = src.read_text(encoding="utf-8").replace("\r\n", "\n")
lines = text.split("\n")
title, author = lines[0].strip(), lines[1].strip()

# 注記の説明の枠（----- で囲まれた部分）と、末尾の底本の情報を除く
body = text.split("-------------------------------------------------------\n")[2]
body = body.split("\n\n\n")[0]

KANJI = r"[\u3005\u3006\u4E00-\u9FFF\uF900-\uFAFF※]"


def to_xhtml(line: str) -> str:
    line = re.sub(r"［＃[^］]*］", "", line)  # 入力者注は落とす
    out_parts = []
    pos = 0
    # ｜親文字《ルビ》 と、漢字の連続《ルビ》
    pat = re.compile(r"｜([^｜《]+)《([^》]+)》|(" + KANJI + r"+)《([^》]+)》")
    for m in pat.finditer(line):
        out_parts.append(html.escape(line[pos:m.start()]))
        base = m.group(1) or m.group(3)
        rt = m.group(2) or m.group(4)
        out_parts.append(f"<ruby>{html.escape(base)}<rt>{html.escape(rt)}</rt></ruby>")
        pos = m.end()
    out_parts.append(html.escape(line[pos:]))
    return "".join(out_parts)


paras = [f"<p>{to_xhtml(l)}</p>" for l in body.split("\n") if l.strip()]
chapter = f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja" lang="ja">
<head>
<meta charset="UTF-8"/>
<title>{html.escape(title)}</title>
<link rel="stylesheet" type="text/css" href="../style/book.css"/>
</head>
<body>
<h1>{html.escape(title)}</h1>
<p class="author">{html.escape(author)}</p>
{chr(10).join(paras)}
<p class="colophon">底本: 青空文庫「羅生門」（芥川龍之介）。著作権の消滅した作品。S0 の計測用の見本として XHTML に変換した。</p>
</body>
</html>
"""

css = """@charset "UTF-8";
html { writing-mode: vertical-rl; -epub-writing-mode: vertical-rl; }
body { font-family: "Hiragino Mincho ProN", serif; line-height: 1.75; }
h1 { font-size: 1.6em; margin: 0 0 0 1em; }
p { margin: 0; text-indent: 0; }
p.author { margin-left: 2em; text-align: end; }
p.colophon { margin-right: 2em; font-size: 0.8em; color: #666; }
rt { font-size: 0.5em; }
"""

opf = f"""<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="ja">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:teraviewer-s0-rashomon</dc:identifier>
<dc:title>{html.escape(title)}</dc:title>
<dc:creator>{html.escape(author)}</dc:creator>
<dc:language>ja</dc:language>
<meta property="dcterms:modified">2026-12-09T00:00:00Z</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="style/book.css" media-type="text/css"/>
<item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine page-progression-direction="rtl">
<itemref idref="ch1"/>
</spine>
</package>
"""

nav = f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja">
<head><meta charset="UTF-8"/><title>目次</title></head>
<body><nav epub:type="toc"><ol><li><a href="text/ch1.xhtml">{html.escape(title)}</a></li></ol></nav></body>
</html>
"""

container = """<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>
"""

files = {
    "META-INF/container.xml": container,
    "OEBPS/content.opf": opf,
    "OEBPS/nav.xhtml": nav,
    "OEBPS/style/book.css": css,
    "OEBPS/text/ch1.xhtml": chapter,
}
out.mkdir(parents=True, exist_ok=True)
with zipfile.ZipFile(out / "rashomon.epub", "w") as z:
    z.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
    for name, data in files.items():
        z.writestr(name, data, compress_type=zipfile.ZIP_DEFLATED)
for name, data in files.items():
    p = out / "rashomon" / name
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(data, encoding="utf-8")
print(f"paragraphs={len(paras)} ruby={chapter.count('<ruby>')} chars={len(body)}")
