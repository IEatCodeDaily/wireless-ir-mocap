"""Fail if any figure/table is first mentioned in the text before it appears in the compiled PDF.

Reading order = (page, column, y). A float counts as shown at its caption ("Fig. N." / "TABLE N.");
a mention is any "Fig. N" / "Table N" word outside that caption, in body text.
Usage: python3 check_float_order.py main.pdf
"""
import re, subprocess, sys
from html import unescape

xml = subprocess.run(["pdftotext", "-bbox-layout", sys.argv[1], "-"], capture_output=True, text=True, check=True).stdout
words = []                                                              # (page, col, y, x, text)
for p, page in enumerate(re.findall(r"<page (.*?)</page>", xml, re.S), 1):
    width = float(re.findall(r'width="([\d.]+)"', page)[0])
    for line in re.findall(r"<line .*?</line>", page, re.S):
        ws = re.findall(r'<word xMin="([\d.]+)" yMin="([\d.]+)"[^>]*>(.*?)</word>', line)
        if not ws:
            continue
        x0, y0 = float(ws[0][0]), float(ws[0][1])
        col = 0 if x0 < width / 2 - 5 else 1
        for i, (x, y, t) in enumerate(ws):
            words.append((p, col, float(y), float(x), unescape(t), i == 0, ws))
key = lambda w: (w[0], w[1], w[2], w[3])                                 # position; pairing below uses pdftotext's flow order

shown, mentions = {}, {}
for i, w in enumerate(words):
    t, nxt = w[4].lstrip("("), (words[i + 1][4] if i + 1 < len(words) else "")
    m_ = re.match(r"(\d+)", nxt or "")
    if t in ("Fig.", "TABLE", "Table") and m_:
        kind = "fig" if t == "Fig." else "tab"
        n = int(m_.group(1))
        is_caption = w[5] and w[4] == t and (t == "TABLE" or re.fullmatch(r"\d+\.", nxt) is not None)      # caption starts a line: "Fig. 2." / "TABLE 2."
        if is_caption:
            shown.setdefault((kind, n), key(w))
        else:
            mentions.setdefault((kind, n), key(w))

bad = []
for k, m in sorted(mentions.items()):
    s = shown.get(k)
    if s is None or m < s:
        bad.append(f"{k[0]} {k[1]}: first mention {m[:3]} before float {s[:3] if s else 'MISSING'}")
for k, s in sorted(shown.items()):
    print(f"{k[0]} {k[1]}: shown p{s[0]} col{s[1]} y{s[2]:.0f}, first mention {mentions.get(k, ('-',))[:3]}")
if bad:
    sys.exit("FLOAT ORDER VIOLATIONS:\n  " + "\n  ".join(bad))
print("float order OK")
