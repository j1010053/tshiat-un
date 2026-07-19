#!/usr/bin/env python3
"""Extract the M0-compatible Japanese pitch-accent regression subset.

The input is a raw DEFLATE prefix of UniDic 2.1.2's `lex.csv`, not the
complete archive. See corpus/japanese_standard_pitch/README.md for provenance.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import re
import zlib
from pathlib import Path

PREFIX_SHA256 = "ad4f9b37057a73b261b129a4458410186e41ab75913a997605113650adc39c58"
LIMIT = 512
VOWELS = "aiueo"
ACCENTED = dict(zip(VOWELS, "áíúéó"))

# Basic gojuon only: long vowels, small kana, /N/, and geminates need M1.
KANA = {
    "ア": "a", "イ": "i", "ウ": "u", "エ": "e", "オ": "o",
    "カ": "ka", "キ": "ki", "ク": "ku", "ケ": "ke", "コ": "ko",
    "サ": "sa", "シ": "si", "ス": "su", "セ": "se", "ソ": "so",
    "タ": "ta", "チ": "ti", "ツ": "tu", "テ": "te", "ト": "to",
    "ナ": "na", "ニ": "ni", "ヌ": "nu", "ネ": "ne", "ノ": "no",
    "ハ": "ha", "ヒ": "hi", "フ": "hu", "ヘ": "he", "ホ": "ho",
    "マ": "ma", "ミ": "mi", "ム": "mu", "メ": "me", "モ": "mo",
    "ヤ": "ya", "ユ": "yu", "ヨ": "yo",
    "ラ": "ra", "リ": "ri", "ル": "ru", "レ": "re", "ロ": "ro",
    "ワ": "wa", "ヲ": "o",
    "ガ": "ga", "ギ": "gi", "グ": "gu", "ゲ": "ge", "ゴ": "go",
    "ザ": "za", "ジ": "zi", "ズ": "zu", "ゼ": "ze", "ゾ": "zo",
    "ダ": "da", "ヂ": "di", "ヅ": "du", "デ": "de", "ド": "do",
    "バ": "ba", "ビ": "bi", "ブ": "bu", "ベ": "be", "ボ": "bo",
    "パ": "pa", "ピ": "pi", "プ": "pu", "ペ": "pe", "ポ": "po",
}


def deep_form(pron: str, accent: int) -> str:
    pieces = []
    for mora, kana in enumerate(pron, start=1):
        piece = KANA[kana]
        if mora == accent:
            piece = piece[:-1] + ACCENTED[piece[-1]]
        pieces.append(piece)
    return "".join(pieces)


def expected_surface(deep: str) -> str:
    result = []
    for symbol in deep:
        if symbol in ACCENTED.values():
            result.append(f"{VOWELS['áíúéó'.index(symbol)]}[H]")
        elif symbol in VOWELS:
            result.append(f"{symbol}[L]")
        else:
            result.append(symbol)
    return " ".join(result)


def extract(prefix: Path) -> list[tuple[str, str, int, str, str]]:
    compressed = prefix.read_bytes()
    digest = hashlib.sha256(compressed).hexdigest()
    if digest != PREFIX_SHA256:
        raise ValueError(f"unexpected prefix SHA-256: {digest}")
    raw = zlib.decompressobj(-zlib.MAX_WBITS).decompress(compressed)
    rows = csv.reader(io.StringIO(raw.decode("utf-8")))
    seen: set[str] = set()
    selected = []
    for row in rows:
        # MeCab's four administrative columns + the 26 UniDic fields.
        if len(row) != 30:
            continue
        surface, pron, accent_type = row[0], row[13], row[27]
        if not re.fullmatch(r"\d+", accent_type) or any(k not in KANA for k in pron):
            continue
        accent = int(accent_type)
        if accent > len(pron):
            continue
        deep = deep_form(pron, accent)
        if deep in seen:
            continue
        seen.add(deep)
        selected.append((surface, pron, accent, deep, expected_surface(deep)))
        if len(selected) == LIMIT:
            break
    if len(selected) != LIMIT:
        raise ValueError(f"only found {len(selected)} eligible unique forms (need {LIMIT})")
    return selected


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("prefix", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    rows = extract(args.prefix)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", encoding="utf-8", newline="") as output:
        output.write("surface\tpron\ta_type\tdeep\texpected_surface\n")
        for surface, pron, accent, deep, expected in rows:
            output.write(f"{surface}\t{pron}\t{accent}\t{deep}\t{expected}\n")


if __name__ == "__main__":
    main()
