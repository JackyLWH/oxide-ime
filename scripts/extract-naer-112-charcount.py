"""從國家教育研究院的附錄 1 擷取常用字排名所需的兩欄。"""

import argparse
import csv
from pathlib import Path

from openpyxl import load_workbook


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workbook", type=Path, metavar="附錄1.xlsx")
    parser.add_argument("output", type=Path, metavar="新輸出檔.csv")
    args = parser.parse_args()

    sheet = "112年語料字頻表"
    columns = ("字", "字頻")
    workbook = load_workbook(args.workbook, read_only=True, data_only=True)
    try:
        rows = workbook[sheet].values
        header = next(rows)
        if any(header.count(column) != 1 for column in columns):
            raise ValueError(f"{sheet}缺少唯一的字及字頻欄")
        char_column, count_column = [header.index(column) for column in columns]
        counts = []
        for index, row in enumerate(rows, start=2):
            char, count = row[char_column], row[count_column]
            if not isinstance(char, str) or type(count) is not int or count <= 0:
                raise ValueError(f"{sheet}第 {index} 列的字或字頻無效")
            counts.append((char, count))
    finally:
        workbook.close()

    with args.output.open("x", encoding="utf-8", newline="") as output:
        writer = csv.writer(output, lineterminator="\n")
        writer.writerow(columns)
        writer.writerows(counts)


if __name__ == "__main__":
    main()
