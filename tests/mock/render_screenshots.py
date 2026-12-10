"""Render README screenshots (docs/screenshots/*.svg) from the real rsmount binary.

Drives `rsmount tui` and `rsmount menu` in a pty against the fake UDisks2
service, captures the terminal screen with pyte and writes SVGs.

Run from the repo root, after `cargo build`:

    pip install pexpect pyte
    tests/mock/run-mock.sh python3 tests/mock/render_screenshots.py
"""
import pexpect, pyte, time, os, html, re

OUT = "docs/screenshots"
PAL = {"black":"#3b4048","red":"#e06c75","green":"#98c379","brown":"#e5c07b","blue":"#61afef",
       "magenta":"#c678dd","cyan":"#56b6c2","white":"#abb2bf",
       "brightblack":"#5c6370","brightred":"#ef7a85","brightgreen":"#a9d68a","brightbrown":"#f0cf8e",
       "brightblue":"#74bdf7","brightmagenta":"#d58ae9","brightcyan":"#6cc7d3","brightwhite":"#e6e9ef"}
FG, BG = "#abb2bf", "#1e2127"
CW, LH, FS = 8.4, 19, 14

import pyte.graphics as _g
_names = ["black","red","green","brown","blue","magenta","cyan","white",
          "brightblack","brightred","brightgreen","brightbrown","brightblue","brightmagenta","brightcyan","brightwhite"]
HEX16 = {_g.FG_BG_256[i].lower(): _names[i] for i in range(16)}

BOX = {"─":(1,1,0,0),"│":(0,0,1,1),"┌":(0,1,0,1),"┐":(1,0,0,1),"└":(0,1,1,0),"┘":(1,0,1,0),
       "├":(0,1,1,1),"┤":(1,0,1,1),"┬":(1,1,0,1),"┴":(1,1,1,0),"┼":(1,1,1,1),
       "╭":(0,1,0,1),"╮":(1,0,0,1),"╰":(0,1,1,0),"╯":(1,0,1,0)}

def color(c, default):
    c = HEX16.get(c.lower(), c) if len(c) == 6 else c
    if c == "default": return default
    if c in PAL: return PAL[c]
    if len(c) == 6:
        try: int(c, 16); return "#" + c
        except ValueError: pass
    return default

class Term:
    def __init__(self, args, rows, cols):
        self.rows, self.cols = rows, cols
        self.scr = pyte.Screen(cols, rows); self.stream = pyte.Stream(self.scr)
        env = dict(os.environ, TERM="xterm-256color"); env.pop("NO_COLOR", None)
        self.c = pexpect.spawn("./target/debug/rsmount", args, encoding="utf-8", timeout=10,
                               dimensions=(rows, cols), env=env)
    def pump(self, t=0.8):
        end = time.time() + t
        while time.time() < end:
            try: self.stream.feed(self.c.read_nonblocking(65536, timeout=0.1))
            except pexpect.TIMEOUT: pass
            except pexpect.EOF: break
    def key(self, k, t=0.8): self.c.send(k); self.pump(t)

def render(scr, title, path):
    rows = []
    for y in range(scr.lines):
        row = []
        for x in range(scr.columns):
            ch = scr.buffer[y][x]
            fg, bg = color(ch.fg, FG), color(ch.bg, BG)
            if ch.reverse: fg, bg = bg, fg
            row.append((ch.data, fg, bg, ch.bold))
        rows.append(row)
    last = max((y for y, r in enumerate(rows) if any(c[0].strip() or c[2] != BG for c in r)), default=0)
    rows = rows[:last + 1]
    pad, bar = 18, 34
    W = scr.columns * CW + 2 * pad
    H = len(rows) * LH + bar + pad + 6

    # colours become CSS classes: keeps the files small
    classes = {}
    def cls(hexcol):
        return classes.setdefault(hexcol, "c%d" % len(classes))

    body = []
    for y, row in enumerate(rows):
        top = bar + 10 + y * LH
        x = 0                                    # backgrounds
        while x < len(row):
            bg = row[x][2]; x2 = x
            while x2 < len(row) and row[x2][2] == bg: x2 += 1
            if bg != BG:
                body.append(f'<rect class="{cls(bg)}b" x="{pad + x*CW:.1f}" y="{top}" width="{(x2-x)*CW:.1f}" height="{LH}"/>')
            x = x2
        lines = {}                               # fg colour -> path data (box drawing)
        hsegs = {}                               # fg colour -> [(x0, x1)] horizontal pieces, merged below
        x = 0
        while x < len(row):
            fg, bold = row[x][1], row[x][3]; x2 = x
            while x2 < len(row) and row[x2][1] == fg and row[x2][3] == bold: x2 += 1
            tok, tstart = "", 0
            def flush(tok, tstart):
                if tok:
                    b = " b" if bold else ""
                    body.append(f'<text class="{cls(fg)}{b}" x="{pad + tstart*CW:.1f}" y="{top + 14}" textLength="{len(tok)*CW:.1f}">{html.escape(tok)}</text>')
            for i in range(x, x2):
                ch = row[i][0]
                if ch in BOX:
                    flush(tok, tstart); tok = ""
                    L, R, U, D = BOX[ch]
                    x0 = pad + i * CW; cx = x0 + CW / 2; cy = top + LH / 2
                    if L: hsegs.setdefault(fg, []).append((x0, cx, cy))
                    if R: hsegs.setdefault(fg, []).append((cx, x0 + CW, cy))
                    d = ""
                    if U: d += f"M{cx:.1f} {top}V{cy:.1f}"
                    if D: d += f"M{cx:.1f} {cy:.1f}V{top+LH}"
                    if d: lines[fg] = lines.get(fg, "") + d
                elif ch.strip():
                    if not tok: tstart = i
                    tok += ch
                else:
                    flush(tok, tstart); tok = ""
            flush(tok, tstart)
            x = x2
        for fg, segs in hsegs.items():
            segs.sort(); merged = []
            for a, b2, cy in segs:
                if merged and abs(merged[-1][1] - a) < 0.01: merged[-1][1] = b2
                else: merged.append([a, b2, cy])
            lines[fg] = lines.get(fg, "") + "".join(f"M{a:.1f} {cy:.1f}H{b2:.1f}" for a, b2, cy in merged)
        for fg, d in lines.items():
            body.append(f'<path class="{cls(fg)}s" d="{d}"/>')

    css = [f'text{{font-family:SFMono-Regular,Consolas,"Liberation Mono",Menlo,"DejaVu Sans Mono",monospace;font-size:{FS}px}}',
           '.b{font-weight:bold}', 'path{fill:none;stroke-width:1.3}']
    for col, name in classes.items():
        css.append(f'.{name}{{fill:{col}}}.{name}b{{fill:{col}}}.{name}s{{stroke:{col}}}')
    o = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W:.0f}" height="{H:.0f}" viewBox="0 0 {W:.0f} {H:.0f}" role="img" aria-label="{html.escape(title)}">',
         '<style>' + "".join(css) + '</style>',
         f'<rect width="{W:.0f}" height="{H:.0f}" rx="10" fill="{BG}"/>',
         f'<rect width="{W:.0f}" height="{bar}" rx="10" fill="#2c313a"/><rect y="20" width="{W:.0f}" height="{bar-20}" fill="#2c313a"/>',
         '<circle cx="20" cy="17" r="6" fill="#ff5f56"/><circle cx="40" cy="17" r="6" fill="#ffbd2e"/><circle cx="60" cy="17" r="6" fill="#27c93f"/>',
         f'<text x="{W/2:.0f}" y="22" text-anchor="middle" style="font-family:-apple-system,Segoe UI,Helvetica,Arial,sans-serif;font-size:12px" fill="#7f848e">{html.escape(title)}</text>']
    open(path, "w").write("\n".join(o + body + ['</svg>']) + "\n")
    print("wrote", path, f"{W:.0f}x{H:.0f}")

# 1) TUI list: mount the USB stick and unlock the LUKS volume
t = Term(["tui"], 14, 108); t.pump(1.0)
t.key("\r", 1.0)                       # mount sdb1
t.key("j", 0.5); t.key("m", 0.8)       # passphrase prompt for sdc1
for ch in "hunter2": t.c.send(ch)
t.pump(0.5); t.key("\r", 1.2)
t.key("k", 0.5)                        # back to the USB stick
render(t.scr, "rsmount tui", f"{OUT}/tui.svg")
# 2) info popup on the selected device
t.key("i", 0.8)
render(t.scr, "rsmount tui: device info", f"{OUT}/tui-info.svg")
t.key("x", 0.4); t.c.send("q"); t.pump(0.5)

# 3) classic bashmount-style menu
m = Term(["menu"], 30, 100); m.pump(1.0)
render(m.scr, "rsmount menu", f"{OUT}/menu.svg")
m.c.send("q\r"); m.pump(0.3)
