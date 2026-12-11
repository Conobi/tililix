#!/usr/bin/env python3
"""Shows a PNG through the Kitty graphics protocol, COLS cells wide: kitty-img FILE [COLS]."""
import base64
import sys

data = base64.standard_b64encode(open(sys.argv[1], "rb").read()).decode()
cols = sys.argv[2] if len(sys.argv) > 2 else "40"
out = sys.stdout
first = True
for i in range(0, len(data), 4096):
    chunk = data[i : i + 4096]
    more = 1 if i + 4096 < len(data) else 0
    head = f"a=T,f=100,c={cols},m={more}" if first else f"m={more}"
    out.write(f"\x1b_G{head};{chunk}\x1b\\")
    first = False
out.write("\n")
out.flush()
