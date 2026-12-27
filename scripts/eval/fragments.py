"""以原文同既有斷句嘅交集為範圍，按首次出現位置抽取連續漢字。"""

import re


def original_boundaries(raw, rows):
    """記錄每段連續漢字喺去除標點後嘅結束位置。"""
    runs = re.findall(r"[\u3400-\u9fff\uf900-\ufaff\U00020000-\U000323af〇]+", raw)
    if "".join(row["text"] for row in rows) != "".join(runs):
        raise ValueError("原文同逐段讀音資料未能對齊")
    end = 0
    boundaries = set()
    for run in runs:
        end += len(run)
        boundaries.add(end)
    return boundaries


def unique_spans(text, offset, boundaries, seen):
    """一次只掃描一個原有斷句。同一份語料嘅各段共用 seen。"""
    for start in range(len(text)):
        for end in range(start + 2, min(start + 4, len(text)) + 1):
            if offset + end - 1 in boundaries:
                break
            fragment = text[start:end]
            if fragment not in seen:
                seen.add(fragment)
                yield start, end
