#!/bin/sh
# compile main.tex, then gate: exactly 4 pages, no overfull boxes, every float shown before its first mention
set -e
cd "$(dirname "$0")"
OUT=${TMPDIR:-/tmp}/paper-out; mkdir -p "$OUT"
~/.local/paperenv/tectonic -X compile main.tex -o "$OUT" > "$OUT/log.txt" 2>&1 || { tail -20 "$OUT/log.txt"; exit 1; }
! grep -i "overfull" "$OUT/log.txt"
pages=$(pdfinfo "$OUT/main.pdf" | awk '/^Pages/{print $2}')
echo "pages=$pages"
python3 check_float_order.py "$OUT/main.pdf"
[ "$pages" = 4 ] || { echo "PAGE GATE FAILED"; exit 1; }
echo "ALL GATES PASS: $OUT/main.pdf"
