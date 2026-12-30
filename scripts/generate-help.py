"""以相同的鍵盤、版面和字型重建四張 Oxide IME 操作說明圖。"""

import argparse
import re
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


PROJECT = Path(__file__).resolve().parent.parent
SCALE = 3
WIDTH, HEIGHT = 1600, 1024
INK, MUTED, LINE = "#132844", "#3F5877", "#CDDAE8"
PALETTE = {
    "plain": ("#EDF2F7", "#526780"),
    "blue": ("#DFEEFC", "#1C5792"),
    "cyan": ("#DDF4F5", "#07636D"),
    "green": ("#E4F4E7", "#245B37"),
    "purple": ("#EFE8FA", "#63358A"),
    "orange": ("#FDECD8", "#824815"),
    "red": ("#FBE7E5", "#873B36"),
}

CANGJIE = dict(zip("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "日月金木水火土竹戈十大中一弓人心手口尸廿山女田難卜重"))
STROKES = (
    ("橫", "一", "U", "7"), ("豎", "丨", "I", "8"), ("撇", "丿", "O", "9"),
    ("點", "丶", "J", "4"), ("折", "乛", "K", "5"), ("通配", "＊", "L", "6"),
)
KEY_ROWS = (
    (("\u0060", 1), *((letter, 1) for letter in "1234567890-="), ("Backspace", 2)),
    (("Tab", 1.5), *((letter, 1) for letter in "QWERTYUIOP[]"), ("\\", 1.5)),
    (("Caps Lock", 1.75), *((letter, 1) for letter in "ASDFGHJKL"), (";", 1), ("'", 1), ("Enter", 2.25)),
    (("Shift", 2.25), *((letter, 1) for letter in "ZXCVBNM,./"), ("Shift", 2.75)),
    (("Ctrl", 1.25), ("Win", 1.25), ("Alt", 1.25), ("Space", 6.25),
     ("Alt", 1.25), ("Win", 1.25), ("Menu", 1.25), ("Ctrl", 1.25)),
)
F4_ROWS = (
    ("繁簡", "繁／簡"),
    ("字集", "香港字／全字"),
    ("字形", "半形／全形"),
    ("標點", "., ／ 。，"),
    ("模糊音", "開／關"),
    ("預設模式", "中／英（下次登入）"),
    ("輸入方案", "倉頡／速成／筆劃／粵拼"),
    ("智能組句", "倉頡、速成、粵拼。筆劃顯示「候選預測」"),
    ("候選預測", "速成同粵拼可分別開關，預設開啟"),
)


def units(*values):
    return tuple(round(value * SCALE) for value in values)


class Guide:
    def __init__(self, title, subtitle, font_path, font_index, logo):
        self.title = title
        self.font_path = font_path
        self.font_index = font_index
        self.fonts = {}
        self.image = Image.new("RGB", units(WIDTH, HEIGHT), "#F4F8FC")
        self.draw = ImageDraw.Draw(self.image)
        self.image.paste(logo, units(44, 26), logo)
        self.text(139, 19, "Oxide IME", 25, MUTED, "lt")
        self.text(137, 48, title, 52, INK, "lt")
        self.text(1551, 79, subtitle, 22, MUTED, "rm")

    def font(self, size):
        if size not in self.fonts:
            self.fonts[size] = ImageFont.truetype(
                str(self.font_path), size * SCALE, index=self.font_index
            )
        return self.fonts[size]

    def text(self, x, y, value, size, color=INK, anchor="lm"):
        self.draw.text(units(x, y), value, font=self.font(size), fill=color, anchor=anchor)

    def text_width(self, value, size):
        return self.draw.textlength(value, font=self.font(size)) / SCALE

    def box(self, bounds, fill, outline=None, radius=12):
        self.draw.rounded_rectangle(
            units(*bounds), radius * SCALE, fill=fill, outline=outline, width=SCALE
        )

    def key(self, x, y, width, label, tone="plain", *, height=43, note=None):
        fill, foreground = PALETTE[tone]
        self.box((x, y, x + width, y + height), fill, LINE, radius=7)
        size = 18 if width > 68 else (15 if len(label) > 3 else 19)
        if note:
            self.text(x + width / 2, y + 13, label, 17, foreground, "mm")
            self.text(x + width / 2, y + 32, note, 17, INK, "mm")
        else:
            self.text(x + width / 2, y + height / 2, label, size, foreground, "mm")

    def panel(self, bounds, title, accent):
        left, top, _, _ = bounds
        self.box(bounds, "#FFFFFF", LINE, radius=18)
        self.box((left + 21, top + 24, left + 27, top + 53), PALETTE[accent][1], radius=3)
        self.text(left + 42, top + 39, title, 28)

    def wrap(self, sentence, width, size):
        words = re.findall(r"[A-Za-z0-9][A-Za-z0-9+'./_-]*|.", sentence)
        lines = []
        line = ""
        for word in words:
            if line and self.text_width(line + word, size) > width:
                if word in "，。、）：「」？！；" and len(line) > 1:
                    lines.append(line[:-1].rstrip())
                    line = line[-1] + word
                    continue
                lines.append(line.rstrip())
                line = ""
            if line or word != " ":
                line += word
        if line:
            lines.append(line)
        return lines

    def bullets(self, bounds, items, accent, *, size=23, gap=8):
        left, top, right, bottom = bounds
        color = PALETTE[accent][1]
        line_height = size + 7
        y = top
        for item in items:
            lines = [line for part in item.splitlines()
                     for line in self.wrap(part, right - left - 23, size)]
            if y + len(lines) * line_height > bottom:
                raise ValueError(f"{self.title} 版面不足以顯示 {item}")
            self.draw.ellipse(units(left, y + 12, left + 7, y + 19), fill=color)
            for line in lines:
                self.text(left + 21, y + line_height / 2, line, size)
                y += line_height
            y += gap

    def card(self, bounds, title, accent, items):
        self.panel(bounds, title, accent)
        left, top, right, bottom = bounds
        self.bullets((left + 27, top + 67, right - 25, bottom - 14), items, accent)

    def table(self, bounds, rows, accent):
        left, top, right, bottom = bounds
        label_width = 111
        columns = len(rows[0]) - 1
        width = (right - left - label_width) / columns
        height = (bottom - top) / len(rows)
        fill, foreground = PALETTE[accent]
        for row, values in enumerate(rows):
            y = top + row * height
            for column, value in enumerate(values):
                x = left if column == 0 else left + label_width + (column - 1) * width
                cell_width = label_width if column == 0 else width
                if self.text_width(value, 22) > cell_width - 10:
                    raise ValueError(f"{self.title} 表格欄位不足以顯示 {value}")
                color = fill if row == 0 or column == 0 else "#F4F8FC"
                self.box((x + 2, y + 2, x + cell_width - 2, y + height - 2), color, radius=6)
                self.text(x + cell_width / 2, y + height / 2, value, 22, foreground, "mm")

    def save(self, output, name):
        path = output / f"{name}.png"
        self.image.save(path, optimize=True)
        print(f"{path.name} {self.image.width}×{self.image.height}")


def keyboard(guide, scheme):
    guide.box((46, 110, 1554, 435), "#FFFFFF", LINE, radius=19)
    style = {
        "Esc": "red", "Backspace": "red", "Enter": "red", "Shift": "purple",
        "F4": "purple", "Ctrl": "cyan", "/": "cyan", "Space": "green",
        **{number: "green" for number in "123456789"},
    }
    notes = {}
    keypad = {}
    if scheme == "shape":
        notes = CANGJIE
        style.update({letter: "blue" for letter in notes})
        style.update({"Z": "orange", "X": "orange", "'": "blue"})
    elif scheme == "stroke":
        for _, root, letter, number in STROKES:
            notes[letter] = root
            style[letter] = "cyan"
            keypad[number] = root
        style.update({"Z": "orange", "X": "orange"})
    elif scheme == "jyutping":
        notes = {"V": "1／4", "X": "2／5", "Q": "3／6"}
        style.update({letter: "cyan" for letter in notes})
        style["'"] = "blue"

    guide.key(66, 126, 55, "Esc", style["Esc"], height=34)
    for index in range(12):
        label = f"F{index + 1}"
        x = 188 + index * 60 + (index // 4) * 12
        guide.key(x, 126, 54, label, style.get(label, "plain"), height=34)
    for row, keys in enumerate(KEY_ROWS):
        x = 66
        y = 175 + row * 49
        for label, span in keys:
            width = span * 62
            guide.key(x, y, width - 4, label, style.get(label, "plain"), note=notes.get(label))
            x += width
    for row, keys in enumerate((("Ins", "Home", "PgUp"), ("Del", "End", "PgDn"))):
        for col, label in enumerate(keys):
            guide.key(1027 + col * 61, 175 + row * 49, 55, label)
    for label, col, row in (("↑", 1, 3), ("←", 0, 4), ("↓", 1, 4), ("→", 2, 4)):
        guide.key(1027 + col * 61, 175 + row * 49, 55, label, "green")
    guide.text(1265, 143, "數字鍵盤", 18, MUTED)
    pad_rows = (
        ("Num", "/", "*", "-"), ("7", "8", "9", "+"), ("4", "5", "6"),
        ("1", "2", "3", "Enter"), ("0", "."),
    )
    for row, labels in enumerate(pad_rows):
        for col, label in enumerate(labels):
            x = 1265 + col * 64
            width = 59
            if label == "0":
                width = 123
            elif row == 4:
                x += 64
            guide.key(
                x, 175 + row * 49, width, label,
                "green" if scheme == "stroke" and label == "Enter" else "cyan" if label in keypad else "plain",
                height=92 if label in ("+", "Enter") else 43,
                note=keypad.get(label),
            )


TOP_LEFT = (46, 455, 787, 709)
TOP_RIGHT = (813, 455, 1554, 709)
BOTTOM_LEFT = (46, 733, 787, 990)
BOTTOM_RIGHT = (813, 733, 1554, 990)


def general(guide):
    keyboard(guide, "general")
    left = (46, 455, 787, 763)
    guide.panel(left, "切換、組字同揀字", "green")
    guide.bullets(
        (73, 522, 762, 751),
        (
            "單獨撳 Shift 可切換中／英。轉做英文時會上屏原碼。",
            "撳空格、上排數字或用滑鼠揀字。分段時會留待最後一次上屏。",
            "撳 ↑／↓ 逐項揀字，可跨頁。撳 Ctrl+↑／↓ 直接翻頁。",
            "撳 ←／→ 逐碼移動。新字碼插喺游標，Backspace 刪左一碼。",
            "主鍵盤 Enter 上屏原碼。詞條預覽最多 20 字元，揀字可輸入全文。",
            "撳 Esc 取消組字。已取代嘅選取文字唔會還原。",
            "可用 Ctrl+/ 切換繁／簡，組字期間一樣適用。",
        ),
        "green", size=21, gap=5,
    )
    guide.card((46, 781, 787, 1001), "常用指令", "cyan", (
        "ztime 時間（24 小時制），zdate 日期（日／月／年）。",
        "倉頡、速成、筆劃用 zv，粵拼用 zc，可揀原文或簡轉繁候選。",
        "全域輸入剪貼簿原文：預設關閉，\n可喺 custom.dict.yaml 設定，例如 Alt+V。長按只輸入一次。",
    ))
    guide.panel((813, 455, 1554, 1001), "F4 設定選單", "purple")
    for index, (label, detail) in enumerate(F4_ROWS):
        y = 522 + index * 34
        if index % 2 == 0:
            guide.box((834, y, 1533, y + 33), "#F4F8FC", radius=5)
        guide.text(856, y + 17, str(index + 1), 19, PALETTE["purple"][1])
        guide.text(896, y + 17, label, 21)
        if guide.text_width(detail, 20) > 1533 - 1072:
            raise ValueError(f"F4 選單欄位不足以顯示 {detail}")
        guide.text(1072, y + 17, detail, 20, MUTED)
    guide.bullets((840, 845, 1524, 986), (
        "用方向鍵移動。撳空格、Enter、上排數字或用滑鼠切換選項。",
        "撳 F4 可開關選單，Esc 可關閉。中文組字期間亦可操作。",
        "轉用另一個輸入方案時，未完成嘅組字會清除。",
    ), "purple", size=21, gap=9)


def homophones(guide, bounds):
    guide.card(bounds, "同音及字根反查", "orange", (
        "撳 ↑／↓ 移到候選字，再撳 Z 查當前方案嘅字根同同音字。",
        "撳 X 逐個讀音查同音同調字。字上方顯示配對到嘅粵拼。",
        "移到另一個同音候選再撳 Z，就可改用嗰個字做來源。",
        "同音候選每頁有 9 項，可用上排 1–9 直接揀字。",
    ))


def segments(guide, bounds):
    guide.card(bounds, "游標及分段揀字", "purple", (
        "撳 ←／→ 逐碼移動，候選只查游標左邊未確認嘅碼。",
        "揀字會確認左段，再查右段。全部揀完先一次過上屏。",
        "喺已確認段末尾撳 ← 可還原原碼。撳 Esc 取消整段。",
        "開啟智能組句後，Ctrl+←／→ 跳分界，單引號 ' 可手動隔碼。",
    ))


def shape(guide):
    keyboard(guide, "shape")
    guide.card(TOP_LEFT, "倉頡及速成取碼", "blue", (
        "倉頡按字根取碼，如 onf → 你。一般候選每頁有 2 項。",
        "速成取首尾碼，如 of → 你。一般候選每頁有 9 項。",
        "速成預設開啟候選預測，可喺 F4 第 9 項切換。",
        "預測會參考最近上屏嘅一至兩個字，喺同組內重排候選。",
    ))
    homophones(guide, TOP_RIGHT)
    guide.card(BOTTOM_LEFT, "智能組句", "blue", (
        "速成預設開啟，可連打 ofvd 揀「你好」。",
        "倉頡預設關閉，可喺 F4 第 8 項開啟。onfvnd → 你好。",
        "倉頡未切分時，兩至五碼搵唔到候選先試組句。六碼起可組句。",
        "組句逾時會顯示「已達上限」。",
    ))
    segments(guide, BOTTOM_RIGHT)


def stroke(guide):
    keyboard(guide, "stroke")
    guide.panel(TOP_LEFT, "筆劃鍵位", "blue")
    guide.table(
        (70, 521, 763, 687),
        [("筆劃", *(item[0] for item in STROKES)), ("字根", *(item[1] for item in STROKES)),
         ("字母鍵", *(item[2] for item in STROKES)), ("小鍵盤", *(item[3] for item in STROKES))],
        "blue",
    )
    guide.card(TOP_RIGHT, "通配及候選預測", "cyan", (
        "L 或小鍵盤 6 可代替任意一筆。用小鍵盤前先開 Num Lock。",
        "例如 UUIU 可查「王」，UULU 亦配對到。",
        "候選預測預設開啟，可喺 F4 第 8 項切換。",
        "預測會參考最近上屏嘅一至兩個字，喺同組內重排候選。",
    ))
    homophones(guide, BOTTOM_LEFT)
    guide.card(BOTTOM_RIGHT, "揀字同組字", "green", (
        "每頁有 9 個候選，可用主鍵盤上排 1–9 揀字。",
        "撳 ↑／↓ 逐項揀字，Ctrl+↑／↓ 翻頁。",
        "撳 ←／→ 逐筆移動，Backspace 刪左一筆，Esc 取消整段。",
        "撳空格、小鍵盤 Enter 或點選揀字；主鍵盤 Enter 上屏原碼。",
    ))


def jyutping(guide):
    keyboard(guide, "jyutping")
    guide.card(TOP_LEFT, "全拼、簡拼及混合輸入", "blue", (
        "可用全拼連打，例如 sikfaan → 食飯。",
        "用簡拼 ghfc 或混拼 gungheifc，都可揀「恭喜發財」。",
        "F4 第 5 項係模糊音，第 8 項係智能組句，兩項預設都開啟。",
        "F4 第 9 項係候選預測，預設開啟，參考最近上屏嘅一至兩個字。",
    ))
    guide.panel(TOP_RIGHT, "聲調鍵", "cyan")
    guide.table(
        (837, 521, 1530, 618),
        [("聲調", "1", "2", "3", "4", "5", "6"),
         ("後綴", "v", "x", "q", "vv", "xx", "qq")],
        "cyan",
    )
    guide.bullets((840, 634, 1529, 692), (
        "可省略聲調。如輸入 ngo 再加 xx，可揀「我」（ngo5）。",
    ), "cyan")
    segments(guide, BOTTOM_LEFT)
    guide.card(BOTTOM_RIGHT, "候選注音同揀字", "green", (
        "如候選字有配對嘅讀音，上方會顯示完整粵拼同聲調。",
        "例如「銀行」嘅「行」可顯示 hong4。",
        "每頁有 9 項。用空格、上排數字或滑鼠揀字，只上屏文字。",
        "用 zc 查剪貼簿候選。組句逾時會顯示「已達上限」。"
    ))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--font", type=Path, required=True, help="Noto Sans CJK HK Bold 字型檔")
    parser.add_argument("--font-index", type=int, help="獨立 OTF 使用 0，標準 Noto CJK TTC 使用 4")
    parser.add_argument("--output", type=Path, default=PROJECT / "assets" / "help")
    args = parser.parse_args()
    font_index = args.font_index
    if font_index is None:
        font_index = 4 if args.font.suffix.lower() == ".ttc" else 0
    args.output.mkdir(parents=True, exist_ok=True)
    with Image.open(PROJECT / "assets" / "oxide-ime.png") as icon:
        logo = icon.convert("RGBA")
    logo = logo.crop(logo.getbbox())
    logo.thumbnail(units(74, 74), Image.Resampling.LANCZOS)
    for name, title, subtitle, draw in (
        ("通用操作", "通用操作", "倉頡、速成、筆劃及粵拼共用", general),
        ("倉頡／速成操作", "倉頡／速成", "字根、同音及智能組句", shape),
        ("筆劃操作", "筆劃", "字母鍵與小鍵盤", stroke),
        ("粵拼操作", "粵拼", "全拼、簡拼及聲調", jyutping),
    ):
        guide = Guide(title, subtitle, args.font, font_index, logo)
        draw(guide)
        guide.save(args.output, name)


if __name__ == "__main__":
    main()
