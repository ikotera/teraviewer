#!/usr/bin/env python3
"""macOS 版 teraviewer のサードパーティ表記を Cargo と配布物から生成する。"""

import argparse
from collections import defaultdict
from functools import cache
import json
from pathlib import Path
import re
import subprocess
import sys
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "THIRD_PARTY_NOTICES.md"
TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin")
PDFIUM = ROOT / "vendor/pdfium"
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)([._-]|$)", re.I)


def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, encoding="utf-8")


def inventory():
    """metadata は版・原文の場所、tree は tv-app の有効な依存経路を得るために使う。"""
    packages = {}
    runtime, build, development = set(), set(), set()
    for target in TARGETS:
        metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                    "--filter-platform", target))
        local = set()
        for pkg in metadata["packages"]:
            key = (pkg["name"], pkg["version"])
            if pkg["id"] in metadata["workspace_members"]:
                local.add(key)
                continue
            if key in packages and packages[key]["id"] != pkg["id"]:
                raise ValueError(f"出典の異なる同名・同版のクレート: {key}")
            packages[key] = pkg
        for edges, dest in (("normal,no-proc-macro", runtime), ("normal,build", build),
                            ("normal,build,dev", development)):
            tree = cargo("tree", "--locked", "-p", "tv-app", "--target", target,
                         "-e", edges, "--prefix", "none", "--format", "{p}")
            for line in tree.splitlines():
                match = re.match(r"^(\S+) v(\S+)(?: |$)", line)
                if not match:
                    raise ValueError(f"cargo tree の出力を解釈できない: {line}")
                key = match.groups()
                if key not in local:
                    dest.add(key)
    return packages, runtime, build - runtime, development - build - runtime


def expression(pkg):
    value = pkg["license"]
    if not value:
        return "ライセンス式の宣言なし"
    # Cargo の旧来の `/` も OR。単純な選択式だけ順序を揃え、AND や WITH は原文を維持する。
    value = re.sub(r"\s*/\s*", " OR ", value)
    if re.fullmatch(r"[a-zA-Z0-9.+-]+(?: OR [a-zA-Z0-9.+-]+)+", value):
        return " OR ".join(sorted(value.split(" OR ")))
    return value


def enum_group(keys, packages):
    groups = defaultdict(list)
    for key in sorted(keys):
        groups[expression(packages[key])].append(key)
    return sorted(groups.items())


@cache
def upstream(url):
    with urlopen(url, timeout=30) as response:
        return response.read().decode("utf-8")


def sources(pkg):
    folder = Path(pkg["manifest_path"]).parent
    files = {path for path in folder.iterdir() if path.is_file() and LICENSE_FILE.match(path.name)}
    if pkg["license_file"]:
        files.add(folder / pkg["license_file"])
    root_notices = {
        "https://github.com/madsmtm/objc2": ("LICENSE.md",),
        "https://github.com/dropbox/rust-alloc-no-stdlib": ("LICENSE",),
        "https://github.com/muja/unrar.rs": ("LICENSE-MIT", "LICENSE-APACHE"),
    }
    extra = []
    # crates.io のアーカイブからルートの表記が省かれている場合だけ、同一リビジョンから取得。
    if not files and (repo := pkg["repository"]) in root_notices:
        rev = json.loads((folder / ".cargo_vcs_info.json").read_text())["git"]["sha1"]
        if not re.fullmatch(r"[0-9a-f]{40}", rev):
            raise ValueError(f"上流リビジョンを確認できない: {pkg['name']}")
        prefix = repo.removeprefix("https://github.com/")
        for name in root_notices[repo]:
            uri = f"https://raw.githubusercontent.com/{prefix}/{rev}/{name}"
            extra.append((name, upstream(uri), uri))
        if repo.endswith("/objc2"):
            # 上流は本文をリンクで示す。著作権者・年は推測で補わない。
            uri = "https://raw.githubusercontent.com/spdx/license-list-data/v3.26.0/text/MIT.txt"
            extra.append(("MIT 許諾本文（ひな形）", upstream(uri), uri))
    bundled = {
        "unrar_sys": "vendor/unrar/license.txt",
        "regex-syntax": "src/unicode_tables/LICENSE-UNICODE",
    }
    if pkg["name"] in bundled:
        files.add(folder / bundled[pkg["name"]])
    if not (files or extra):
        raise ValueError(f"許諾原文が見つからない: {pkg['name']} {pkg['version']}。配布元を確認すること")
    return [(path.relative_to(folder).as_posix(), path.read_text(encoding="utf-8"), None)
            for path in sorted(files)] + extra


def pdfium_section():
    tag = re.search(r'^PDFIUM_TAG="(chromium/\d+)"$',
                    (ROOT / "scripts/fetch_pdfium.sh").read_text(), re.M)
    if not tag:
        raise ValueError("fetch_pdfium.sh で PDFium の固定タグを読めない")
    if (PDFIUM / ".fetched").read_text().split()[0] != tag[1]:
        raise ValueError("PDFium が固定の版と異なる。scripts/fetch_pdfium.sh を実行すること")
    if not (PDFIUM / "LICENSE").is_file() or not (PDFIUM / "licenses/pdfium.txt").is_file():
        raise ValueError("PDFium 配布物の LICENSE または licenses/pdfium.txt がない")
    items = sorted(path.name for path in (PDFIUM / "licenses").iterdir() if path.is_file())
    freetype_credit = []
    if "freetype.txt" in items:
        # chromium/8179 の DEPS が固定する FreeType の src/base/ftinit.c による。
        freetype_years = {"chromium/8179": "1996–2026"}.get(tag[1])
        if not freetype_years:
            raise ValueError("PDFium の FreeType の版と著作権年を確認すること")
        freetype_credit = [
            "FreeType は同梱の FreeType Project License（FTL）に従う。",
            "This software is based in part on the work of the FreeType Team.",
            f"Portions of this software are copyright © {freetype_years} The FreeType Project (www.freetype.org). All rights reserved.",
            "",
        ]
    return [
        "## PDFium と配布物が列挙する内蔵部品", "",
        f"[bblanchon/pdfium-binaries の macOS 配布物](https://github.com/bblanchon/pdfium-binaries/releases/tag/{tag[1].replace('/', '%2F')})（`{tag[1]}`）を使用。",
        "配布物の原文を優先し、`LICENSE`（配布用ビルドの MIT 表記）は `PDFium-LICENSE.txt`、",
        "`licenses/` は `PDFium-Licenses/` として `.app` の `Contents/Resources/` に置く。",
        f"配布物付属の内蔵部品の表記は次の {len(items)} ファイル（部品数とは異なる）。", "",
        *(f"- `{name}`" for name in items), "",
        *freetype_credit,
        "This software is based in part on the work of the Independent JPEG Group.", "",
    ]


def render():
    packages, runtime, build, development = inventory()
    groups = enum_group(runtime, packages)
    texts = {}
    result = [
        "# サードパーティのライセンス表記", "",
        "`scripts/gen_third_party_notices.py` による生成物。macOS の Apple Silicon・Intel 向け `tv-app` が対象。",
        "Cargo の固定版と有効な通常依存を列挙する。リンク時に除去されたコードまで判別するものではない。",
        "各クレートの許諾原文・著作権表記を末尾に掲載し、行末の空白を除いて同じ本文は共用する。",
        "macOS のシステム提供部品と Rust ツールチェーンの標準ライブラリは Cargo の集計外。",
        "`OR` は選択可、`AND` は両方が適用される。原文の併記は、選べるすべての条件を課すものではない。", "",
        f"## Rust の通常依存（{len(runtime)} クレート・版）", "",
        "| ライセンス式 | 件数 |", "|---|---:|",
        *(f"| `{license_}` | {len(keys)} |" for license_, keys in groups), "",
    ]
    for license_, keys in groups:
        result.extend([f"### {license_}", ""])
        for key in keys:
            pkg = packages[key]
            name, version = key
            if not pkg["license"]:
                raise ValueError(f"ライセンス式の宣言なし: {name} {version}。配布条件を確認すること")
            refs = []
            for title, text, url in sources(pkg):
                if not text.strip():
                    raise ValueError(f"空の許諾原文: {name} {version} {title}")
                # 行末の空白だけを除き、掲載する原文の文言は変更しない。
                text = "\n".join(line.rstrip(" \t") for line in text.split("\n"))
                number = texts.setdefault(text, len(texts) + 1)
                ref = f"[{title}](#license-text-{number})"
                refs.append(f"{ref}（[取得元]({url})）" if url else ref)
            result.append(f"- `{name} {version}` — " + "、".join(refs))
        result.append("")

    result.extend(["## 配布上の注意", ""])
    for name, version in sorted(runtime):
        license_ = expression(packages[name, version])
        if "MPL-2.0" in license_:
            source = f"https://crates.io/api/v1/crates/{name}/{version}/download"
            result.append(f"- `{name} {version}`（MPL 2.0）: 受領者は同梱版の[ソースコード]({source})を無償で取得できる。変更を加えて配布する場合は、実際の変更済みソースの入手方法を案内する。")
        if re.search(r"\b(?:A|L)?GPL-", license_):
            result.append(f"- 要確認: `{name} {version}`（{license_}）。選択する条件とリンク形態を配布前に確認すること。")
    result.extend([
        "- `unrar_sys` の同梱 C++ 実装は unRAR 独自許諾。展開に使用し、RAR 互換の圧縮ソフト開発・圧縮方式の再現には使用しない。Rust ラッパーの MIT / Apache-2.0 とは別の条件。",
        "- `regex-syntax` に同梱される Unicode データの表記、`jpeg-encoder` の Independent JPEG Group（IJG）許諾も原文を掲載。",
        "- `objc2` 系では上流の許諾方針と MIT 許諾本文を掲載。上流は Apple Software Development Kit（SDK）由来部分の扱いについて不確実性を明記している。Apple のシステムフレームワーク自体は同梱しない。",
        "- `libsqlite3-sys` が内蔵する SQLite は [SQLite の著作権方針](https://sqlite.org/copyright.html)のとおりパブリックドメイン。",
        "- `ui/` の JavaScript・CSS・フォント: 外部ライブラリ・フォントの同梱は確認されていない。`ui/` は自作、システムフォントは macOS が提供し、利用者の本の埋め込みフォントは本に属する。", "",
        *pdfium_section(),
        "## ビルド専用・開発専用の Rust 依存（参考）", "",
        "通常の依存にも現れるクレートは通常依存に計上。ビルドスクリプトや手続きマクロの実行のみに使うクレート、",
        "テスト専用経路のクレートのライセンス式は下記のとおり。これらの実行用コードは同梱対象と数えない。", "",
    ])
    for title, keys in (("ビルド専用", build), ("開発・テスト専用", development)):
        result.extend([f"### {title}（{len(keys)} クレート・版）", ""])
        if not keys:
            result.extend(["該当なし（他の経路でも使うクレートは除く）。", ""])
        for license_, members in enum_group(keys, packages):
            result.append(f"- `{license_}`（{len(members)}）: " + "、".join(f"`{n} {v}`" for n, v in members))
        result.append("")
    result.extend(["## Rust 依存の許諾原文", ""])
    for text, number in texts.items():
        fence = "`" * max(3, 1 + max(map(len, re.findall(r"`+", text)), default=0))
        result.extend([f'<a id="license-text-{number}"></a>', f"### 原文 {number}", "",
                       fence + "text", text.removesuffix("\n"), fence, ""])
    return "\n".join(result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="書き込まず、再生成結果と一致するか確認")
    args = parser.parse_args()
    rendered = render().encode("utf-8")
    if args.check:
        if not OUTPUT.is_file() or OUTPUT.read_bytes() != rendered:
            sys.exit("THIRD_PARTY_NOTICES.md が再生成結果と一致しない")
        print("THIRD_PARTY_NOTICES.md は再生成結果と一致")
    else:
        OUTPUT.write_bytes(rendered)
        print("THIRD_PARTY_NOTICES.md を生成")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"ライセンス表記の生成に失敗: {error}")
