#!/usr/bin/env python3
"""S7 の確認用の EPUB を作る（docs/steps/S7.md）。リポジトリには置かない。スクラッチに作り、確認が終わったら消す。

使い方（リポジトリの直下で）:
  python3 -I scripts/make_sample_epubs.py <出力フォルダ> [--rashomon prototypes/s0-tauri/samples/rashomon.epub]

作るもの:
  vertical.epub  EPUB 3。縦書き・右開き（電書協の vrtl のクラス）、ルビ・縦中横・圏点・画像（大きな絵）・脚注（noteref と aside）・
                 本の中のリンク・外部のリンク・埋め込みフォント（IDPF 方式で難読化）・page-list・目次の入れ子。
                 本文は青空文庫の「羅生門」（芥川龍之介、著作権消滅。prototypes の素材から読むだけ）と自作の文。
                 安全の確かめ用に、本のスクリプト・イベントの属性・外部の画像（http）を入れる（動いてはいけない）。
  english.epub   EPUB 2（NCX・guide）。横書き・左開きの英語（自作の文）。脚注は通常のリンク。
  fixed.epub     固定レイアウト（pre-paginated）。右開き、page-spread-right/left、表紙は単独。1 ページ 600×800 の絵。
"""
import argparse
import hashlib
import os
import struct
import sys
import zipfile
import zlib
import re

UID = "urn:uuid:7e1c2a3b-0000-4000-8000-teraviewers7"


def png(w, h, color, bars=0, bar=(255, 255, 255)):
    """単色の地に、左上から bars 本の縦の帯を描いた PNG（ページの見分け用）。"""
    rows = []
    for y in range(h):
        row = bytearray([0])
        for x in range(w):
            c = color
            if bars and 40 <= y < h - 40:
                k = (x - 40) // 30
                if 0 <= k < bars and (x - 40) % 30 < 18:
                    c = bar
            row += bytes(c)
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def obfuscate_idpf(data, uid):
    key = hashlib.sha1("".join(uid.split()).encode()).digest()
    b = bytearray(data)
    for i in range(min(1040, len(b))):
        b[i] ^= key[i % len(key)]
    return bytes(b)


def write_epub(path, files):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr(zipfile.ZipInfo("mimetype"), "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        for name, data in files:
            z.writestr(name, data, compress_type=zipfile.ZIP_DEFLATED)


CONTAINER = """<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"""


def rashomon_paragraphs(path):
    """羅生門の段落（ルビ付きの XHTML の断片）。無ければ自作の文。"""
    if path and os.path.exists(path):
        with zipfile.ZipFile(path) as z:
            src = z.read("OEBPS/text/ch1.xhtml").decode("utf-8")
        body = src.split("<body", 1)[1].split(">", 1)[1].rsplit("</body>", 1)[0]
        paras = re.findall(r"<p[^>]*>.*?</p>", body, re.S)
        if paras:
            return paras
    base = "ある日の<ruby>暮方<rt>くれがた</rt></ruby>の事である。一人の<ruby>下人<rt>げにん</rt></ruby>が、羅生門の下で雨やみを待っていた。"
    return [f"<p>{base * 6}</p>" for _ in range(30)]


def vertical_epub(out, rashomon):
    paras = rashomon_paragraphs(rashomon)
    half = len(paras) // 2
    css = """@charset "UTF-8";
@font-face { font-family: "TvSample"; src: url("../fonts/sample.ttf"); }
html.vrtl { writing-mode: vertical-rl; -webkit-writing-mode: vertical-rl; -epub-writing-mode: vertical-rl; }
body { font-family: serif; line-height: 1.75; }
h1 { font-size: 1.6em; margin-left: 2em; }
p { text-indent: 1em; margin: 0; }
.tcy { -webkit-text-combine: horizontal; text-combine-upright: all; -epub-text-combine: horizontal; }
.sesame { font-style: normal; -webkit-text-emphasis-style: sesame; text-emphasis-style: sesame; }
.latin { font-family: "TvSample", serif; font-size: 1.4em; }
.fig { text-align: center; text-indent: 0; }
.red { color: #c00; }
"""
    font = b""
    for cand in ("/System/Library/Fonts/Supplemental/Chalkduster.ttf", "/System/Library/Fonts/Supplemental/Papyrus.ttc"):
        if os.path.exists(cand) and cand.endswith(".ttf"):
            font = open(cand, "rb").read()
            break

    def doc(title, body, extra_head=""):
        return f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja" class="vrtl">
<head><meta charset="UTF-8"/><title>{title}</title>
<link rel="stylesheet" type="text/css" href="../style/book.css"/>{extra_head}</head>
<body>{body}</body></html>"""

    ch1 = doc("はじめに", f"""
<h1 id="top">はじめに</h1>
<p id="p1">この本は teraviewer の確かめのための本です。<ruby>縦書<rt>たてが</rt></ruby>きの<ruby>組版<rt>くみはん</rt></ruby>、<span class="tcy">12</span>月<span class="tcy">31</span>日のような<ruby>縦中横<rt>たてちゅうよこ</rt></ruby>、<em class="sesame">圏点</em>の表示を見ます。</p>
<p>注のある文です<a epub:type="noteref" href="#fn1" id="ref1">＊１</a>。別の章の注<a epub:type="noteref" href="ch3.xhtml#fn3">＊２</a>もあります。</p>
<p>本の中のリンク: <a href="ch3.xhtml#target">第三章の印へ</a>。外部のリンク: <a href="https://example.com/">example.com</a>。</p>
<p class="latin">Embedded Font Sample — TvSample</p>
<p class="red">色の付いた文字（赤）。</p>
<span epub:type="pagebreak" id="pg1" title="1"/>
<p class="fig"><img src="../images/big.png" alt="大きな絵"/></p>
<p>絵の後の文です。<img src="http://example.com/x.png" alt="外部の絵"/><img src="missing.png" alt="" onerror="window.__tvBookOnerror=1;parent.__tvBookOnerror=1"/></p>
<script>window.__tvBookScript = 1; parent.__tvBookScript = 1;</script>
<aside epub:type="footnote" id="fn1"><p>＊１　これは脚注の本文です。<ruby>脚注<rt>きゃくちゅう</rt></ruby>はポップアップで出ます。</p></aside>
<span epub:type="pagebreak" id="pg2" title="2"/>
{''.join(paras[:6])}
""")
    ch2 = doc("羅生門", f"""
<h1 id="rashomon">羅生門</h1>
<p>芥川龍之介</p>
<span epub:type="pagebreak" id="pg3" title="3"/>
{''.join(paras[:half])}
<span epub:type="pagebreak" id="pg4" title="4"/>
<h2 id="half">後半</h2>
{''.join(paras[half:])}
""")
    ch3 = doc("おわりに", f"""
<h1>おわりに</h1>
<p id="target">ここが第三章の印です。リンクで移ってきたら、ツールバーの「戻る」で元の場所に戻れます。</p>
<span epub:type="pagebreak" id="pg5" title="5"/>
<aside epub:type="footnote" id="fn3"><p>＊２　別の章（第三章）にある脚注の本文です。</p></aside>
{''.join(paras[-4:])}
""")
    nav = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="ja">
<head><title>目次</title></head><body>
<nav epub:type="toc" id="toc"><h1>目次</h1><ol>
<li><a href="text/ch1.xhtml">はじめに</a></li>
<li><a href="text/ch2.xhtml"><ruby>羅生門<rt>らしょうもん</rt></ruby></a><ol><li><a href="text/ch2.xhtml#half">後半</a></li></ol></li>
<li><a href="text/ch3.xhtml">おわりに</a></li>
</ol></nav>
<nav epub:type="page-list" hidden=""><ol>
<li><a href="text/ch1.xhtml#pg1">1</a></li><li><a href="text/ch1.xhtml#pg2">2</a></li>
<li><a href="text/ch2.xhtml#pg3">3</a></li><li><a href="text/ch2.xhtml#pg4">4</a></li><li><a href="text/ch3.xhtml#pg5">5</a></li>
</ol></nav>
</body></html>"""
    opf = f"""<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" xml:lang="ja">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">{UID}</dc:identifier><dc:title>縦書きの確かめ</dc:title><dc:creator>芥川龍之介ほか</dc:creator>
<dc:language>ja</dc:language><meta property="dcterms:modified">2026-12-09T00:00:00Z</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="style/book.css" media-type="text/css"/>
<item id="big" href="images/big.png" media-type="image/png"/>
<item id="font" href="fonts/sample.ttf" media-type="font/ttf"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml" properties="scripted"/>
<item id="c2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="c3" href="text/ch3.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine page-progression-direction="rtl"><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/></spine>
</package>"""
    enc = """<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
<enc:CipherData><enc:CipherReference URI="OEBPS/fonts/sample.ttf"/></enc:CipherData></enc:EncryptedData>
</encryption>"""
    files = [("META-INF/container.xml", CONTAINER), ("OEBPS/content.opf", opf), ("OEBPS/nav.xhtml", nav),
             ("OEBPS/style/book.css", css), ("OEBPS/images/big.png", png(1200, 1800, (70, 110, 160), 5)),
             ("OEBPS/text/ch1.xhtml", ch1), ("OEBPS/text/ch2.xhtml", ch2), ("OEBPS/text/ch3.xhtml", ch3)]
    if font:
        files += [("META-INF/encryption.xml", enc), ("OEBPS/fonts/sample.ttf", obfuscate_idpf(font, UID))]
    write_epub(os.path.join(out, "vertical.epub"), files)


WORDS = ("the quick brown fox jumps over a lazy dog while reading an old book about rivers mountains and "
         "quiet towns where people walk slowly through the morning light and talk about the weather").split()


def english_epub(out):
    def para(seed, n):
        w = [WORDS[(seed * 7 + i * 13) % len(WORDS)] for i in range(n)]
        s = " ".join(w)
        return s[0].upper() + s[1:] + "."

    def doc(title, body):
        return f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">
<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="en"><head><title>{title}</title>
<link rel="stylesheet" type="text/css" href="style.css"/></head><body>{body}</body></html>"""
    chs = []
    for c in range(1, 4):
        body = f'<h1 id="c{c}">Chapter {c}</h1>'
        for i in range(40):
            body += f"<p>{para(c * 100 + i, 40 + i % 20)}</p>"
            if i == 3 and c == 1:
                body += '<p>See the <a href="notes.xhtml#n1" id="r1">note 1</a> and <a href="ch3.xhtml#c3">Chapter 3</a>. Search word: <em>teraviewer</em>.</p>'
                body += '<p><img src="pic.png" alt="picture"/></p>'
        chs.append(doc(f"Chapter {c}", body))
    notes = doc("Notes", '<h1>Notes</h1><p id="n1">1. This is the first note (EPUB 2 has no noteref, so this is a normal link).</p>')
    css = "body { font-family: Georgia, serif; } h1 { text-align: center; } p { text-indent: 1.5em; margin: 0 0 .3em; }"
    ncx = """<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><head><meta name="dtb:uid" content="urn:uuid:en-sample"/></head>
<docTitle><text>English Sample</text></docTitle><navMap>
<navPoint id="n1" playOrder="1"><navLabel><text>Chapter 1</text></navLabel><content src="ch1.xhtml"/></navPoint>
<navPoint id="n2" playOrder="2"><navLabel><text>Chapter 2</text></navLabel><content src="ch2.xhtml"/></navPoint>
<navPoint id="n3" playOrder="3"><navLabel><text>Chapter 3</text></navLabel><content src="ch3.xhtml"/></navPoint>
<navPoint id="n4" playOrder="4"><navLabel><text>Notes</text></navLabel><content src="notes.xhtml"/></navPoint>
</navMap></ncx>"""
    opf = """<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
<dc:identifier id="uid">urn:uuid:en-sample</dc:identifier><dc:title>English Sample</dc:title><dc:creator>Teraviewer Test</dc:creator><dc:language>en</dc:language>
</metadata>
<manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="css" href="style.css" media-type="text/css"/>
<item id="pic" href="pic.png" media-type="image/png"/>
<item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="c3" href="ch3.xhtml" media-type="application/xhtml+xml"/>
<item id="notes" href="notes.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine toc="ncx"><itemref idref="c1"/><itemref idref="c2"/><itemref idref="c3"/><itemref idref="notes"/></spine>
<guide><reference type="text" title="Start" href="ch1.xhtml"/></guide>
</package>"""
    files = [("META-INF/container.xml", CONTAINER), ("OEBPS/content.opf", opf), ("OEBPS/toc.ncx", ncx),
             ("OEBPS/style.css", css), ("OEBPS/pic.png", png(800, 500, (190, 120, 60), 3)),
             ("OEBPS/notes.xhtml", notes)] + [(f"OEBPS/ch{i + 1}.xhtml", d) for i, d in enumerate(chs)]
    write_epub(os.path.join(out, "english.epub"), files)


def fixed_epub(out):
    n = 7
    pages, items, refs = [], [], []
    colors = [(200, 60, 60), (60, 160, 80), (60, 90, 200), (200, 160, 40), (140, 60, 170), (40, 150, 160), (120, 120, 120)]
    for i in range(n):
        pages.append((f"OEBPS/img/p{i + 1}.png", png(600, 800, colors[i], i + 1)))
        x = f"""<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>p{i + 1}</title>
<meta name="viewport" content="width=600, height=800"/>
<style>html, body {{ margin: 0; padding: 0; width: 600px; height: 800px; }} img {{ display: block; width: 600px; height: 800px; }}</style>
</head><body><img src="../img/p{i + 1}.png" alt="page {i + 1}"/></body></html>"""
        pages.append((f"OEBPS/xhtml/p{i + 1}.xhtml", x))
        items.append(f'<item id="x{i + 1}" href="xhtml/p{i + 1}.xhtml" media-type="application/xhtml+xml"/>'
                     f'<item id="i{i + 1}" href="img/p{i + 1}.png" media-type="image/png"/>')
        side = "" if i == 0 else (' properties="page-spread-right"' if i % 2 == 1 else ' properties="page-spread-left"')
        refs.append(f'<itemref idref="x{i + 1}"{side}/>')
    nav = """<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>toc</title></head><body>
<nav epub:type="toc"><ol><li><a href="xhtml/p1.xhtml">表紙</a></li><li><a href="xhtml/p4.xhtml">4 ページ</a></li></ol></nav></body></html>"""
    opf = f"""<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid" prefix="rendition: http://www.idpf.org/vocab/rendition/#">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:fixed-sample</dc:identifier><dc:title>固定レイアウトの確かめ</dc:title><dc:language>ja</dc:language>
<meta property="dcterms:modified">2026-12-09T00:00:00Z</meta>
<meta property="rendition:layout">pre-paginated</meta><meta property="rendition:spread">landscape</meta>
</metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>{''.join(items)}</manifest>
<spine page-progression-direction="rtl">{''.join(refs)}</spine>
</package>"""
    files = [("META-INF/container.xml", CONTAINER), ("OEBPS/content.opf", opf), ("OEBPS/nav.xhtml", nav)] + pages
    write_epub(os.path.join(out, "fixed.epub"), files)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--rashomon", default="prototypes/s0-tauri/samples/rashomon.epub")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    vertical_epub(a.out, a.rashomon)
    english_epub(a.out)
    fixed_epub(a.out)
    for f in sorted(os.listdir(a.out)):
        print(f, os.path.getsize(os.path.join(a.out, f)))


if __name__ == "__main__":
    sys.exit(main())
