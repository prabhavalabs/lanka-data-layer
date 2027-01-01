"""Mean and median monthly pay by district, read from the chart of the Labour Force Survey annual reports.

The Department of Census and Statistics prints district pay only as a bar chart ("Mean & median monthly
salary of paid employees - district level"). In the 2023, 2024 and 2025 reports the chart is vector
drawing: each bar is a rectangle with exact coordinates, so its height against the printed axis gives the
value. One step of the drawing grid (0.12 pt) is Rs 65 to 90; values are rounded to Rs 100. The national
row is the printed "Total" of monthly earners in table 4.6.

    python3 read_chart.py 2023=LFS2023.pdf 2024=LFS2024.pdf 2025=LFS2025.pdf > dcs-lfs-district-pay.csv

Needs pdfplumber. Reports: https://www.statistics.gov.lk/LabourForce/StaticalInformation/AnnualReports
"""

import csv
import re
import sys

import pdfplumber

# p-code: every spelling the reports use
DISTRICTS = {
    "LK11": ["Colombo"], "LK12": ["Gampaha"], "LK13": ["Kalutara"],
    "LK21": ["Kandy"], "LK22": ["Matale"], "LK23": ["Nuwara Eliya"],
    "LK31": ["Galle"], "LK32": ["Matara"], "LK33": ["Hambantota"],
    "LK41": ["Jaffna"], "LK42": ["Mannar"], "LK43": ["Vavuniya", "Vavunia"],
    "LK44": ["Mullaitivu", "Mullativu"], "LK45": ["Kilinochchi", "Kilinochchci"],
    "LK51": ["Batticaloa"], "LK52": ["Ampara"], "LK53": ["Trincomalee"],
    "LK61": ["Kurunegala"], "LK62": ["Puttalam"],
    "LK71": ["Anuradhapura"], "LK72": ["Polonnaruwa"],
    "LK81": ["Badulla"], "LK82": ["Monaragala", "Moneragala"],
    "LK91": ["Ratnapura", "Rathnapura"], "LK92": ["Kegalle"],
}
CODE = {name: code for code, names in DISTRICTS.items() for name in names}
MEAN, MEDIAN = (0.576, 0.741, 0.882), (0.753, 0.878, 0.996)


def near(colour, want):
    return colour is not None and len(colour) == 3 and all(abs(a - b) < 0.01 for a, b in zip(colour, want))


def chart(pdf):
    """The page whose upright-turned text names all 25 districts, with that text by position."""
    for page in pdf.pages[30:50]:
        columns = {}
        for c in page.chars:
            if not c["upright"]:
                columns.setdefault(round(c["x0"]), []).append(c)
        names = {}
        for x, chars in columns.items():
            text = "".join(c["text"] for c in sorted(chars, key=lambda c: -c["top"])).strip()
            if text in CODE:
                size = chars[0]["x1"] - chars[0]["x0"]
                names[x + size / 2] = CODE[text]
        if len(names) == 25 and len(set(names.values())) == 25:
            return page, names
    raise SystemExit("no page names 25 districts under a chart")


def national(pdf):
    """Mean and median pay of monthly earners, both sexes: the first numbers of table 4.6, a left-column table."""
    for page in pdf.pages[30:50]:
        text = page.crop((0, 0, page.width / 2, page.height)).extract_text() or ""
        if "Table 4.6: Mean & median monthly gross salary" in text:
            part = text[text.index("Table 4.6") :]
            found = [re.search(rf"^{k} +([\d,]+) +[\d,]+ +[\d,]+ ", part, re.M) for k in ("Mean", "Median")]
            assert all(found), part[:600]
            return [int(m.group(1).replace(",", "")) for m in found]
    raise SystemExit("table 4.6 not found")


def read(path):
    with pdfplumber.open(path) as pdf:
        page, names = chart(pdf)
        lines = [r for r in page.rects if 400 < r["width"] < 430 and r["height"] < 1]
        middle = sorted((r["top"] + r["bottom"]) / 2 for r in lines)
        gaps = {round(b - a, 0) for a, b in zip(middle, middle[1:])}
        assert len(gaps) == 1, f"the grid lines are not evenly spaced: {gaps}"
        step = (middle[-1] - middle[0]) / (len(middle) - 1)
        # the axis labels, in thousands of rupees, beside the grid lines
        labels = {}
        for w in page.extract_words():
            if w["x1"] < lines[0]["x0"] and w["text"].isdigit():
                y = (w["top"] + w["bottom"]) / 2
                k = min(range(len(middle)), key=lambda i: abs(middle[i] - y))
                if abs(middle[k] - y) < 1.5:
                    labels[k] = int(w["text"])
        per_line = {(labels[a] - labels[b]) / (b - a) for a in labels for b in labels if a < b}
        assert len(per_line) == 1, f"uneven axis: {labels}"
        zero, unit = middle[-1], per_line.pop() * 1000 / step
        assert all(abs((len(middle) - 1 - k) * step * unit / 1000 - v) < 0.01 for k, v in labels.items()), "axis does not start at 0"
        out = dict(zip((("LK", "mean"), ("LK", "median")), national(pdf)))
        for r in page.rects:
            if abs(r["bottom"] - zero) > 0.8 or r["width"] > 5:
                continue
            kind = "mean" if near(r["non_stroking_color"], MEAN) else "median" if near(r["non_stroking_color"], MEDIAN) else None
            if kind:
                at = (r["x0"] + r["x1"]) / 2
                x = min(names, key=lambda n: abs(n - at))
                assert abs(x - at) < 8 and (names[x], kind) not in out, (names[x], kind, x, at)
                out[names[x], kind] = round((zero - r["top"]) * unit / 100) * 100
        assert len(out) == 52, f"{len(out) - 2} bars instead of 50"
        return out


if __name__ == "__main__":
    w = csv.writer(sys.stdout, lineterminator="\n")
    w.writerow(["year", "code", "area", "mean_lkr", "median_lkr"])
    for arg in sys.argv[1:]:
        year, path = arg.split("=", 1)
        values = read(path)
        for code, names in {"LK": ["Sri Lanka"], **DISTRICTS}.items():
            w.writerow([year, code, names[0], values[code, "mean"], values[code, "median"]])
