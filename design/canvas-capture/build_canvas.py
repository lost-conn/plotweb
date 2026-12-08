"""Turn captured PlotWeb DOM snapshots (out/*.json) into a Design canvas under canvas/project/."""
import json, os, re, glob, html, datetime

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "out")
ROOT = os.path.join(HERE, "canvas")
PROJ = os.path.join(ROOT, "project")
os.makedirs(PROJ, exist_ok=True)
LOGO = "/_blob/9853aff5323c2f4fb9cc4d7ecfcf41d1"
FONTS = "https://fonts.googleapis.com/css2?family=Playwrite+DE+Grund:wght@100..400&family=Macondo+Swash+Caps&family=Source+Sans+3:wght@400;500;600&display=swap"

caps = {os.path.basename(f)[:-5]: json.load(open(f)) for f in glob.glob(os.path.join(OUT, "*.json"))}


def rules(css):
    out, depth, cur = [], 0, ""
    for ch in css:
        cur += ch
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                out.append(cur.strip())
                cur = ""
    return out


R = {k: rules(v["css"]) for k, v in caps.items()}
light_only = [r for r in R["book-editor-light"] if r not in set(R["book-editor"])]

# Order-preserving union, seeded from the richest page.
merged = list(R["book-editor"])
seen = set(merged)
for k in sorted(R):
    if k == "book-editor-light":
        continue
    prev = None
    for r in R[k]:
        if r in seen:
            prev = r
            continue
        pos = merged.index(prev) + 1 if prev is not None else 0
        merged.insert(pos, r)
        seen.add(r)
        prev = r

def pretty(r):
    sel, body = r.split("{", 1)
    decls = [d.strip() for d in body.rsplit("}", 1)[0].split(";") if d.strip()]
    return sel.strip() + " {\n" + "".join(f"  {d};\n" for d in decls) + "}"


tokens = [pretty(r) for r in merged if r.startswith(":root")]
rest = [r for r in merged if not r.startswith(":root")]
HEADER = """/* PlotWeb — shared stylesheet for every artboard on this canvas.
   Captured from the running app (rinch theme + PlotWeb's own CSS), dark theme.
   Edit a token in the :root blocks below and every artboard follows.
   plotweb-light.css overrides the two theme blocks for light mode. */
"""
open(os.path.join(PROJ, "plotweb.css"), "w").write(
    HEADER + "\n/* ── Design tokens ── */\n" + "\n".join(tokens) + "\n\n/* ── Components & pages ── */\n" + "\n".join(rest) + "\n")
open(os.path.join(PROJ, "plotweb-light.css"), "w").write(
    "/* Light theme: overrides the dark :root theme blocks in plotweb.css. Link after it. */\n" + "\n".join(pretty(r) for r in light_only) + "\n")


def clean_body(b):
    b = re.sub(r"<style\b[^>]*>.*?</style>", "", b, flags=re.S)
    b = re.sub(r'\sdata-rid="[^"]*"', "", b)
    b = b.replace('src="/assets/logo.png"', f'src="{LOGO}"').replace('src="assets/logo.png"', f'src="{LOGO}"')
    return b


# (capture, file, title, row)
BOARDS = [
    ("login", "Main.dc.html", "Login", 0),
    ("register", "Register.dc.html", "Register", 0),
    ("forgot", "ForgotPassword.dc.html", "Forgot password", 0),
    ("reset", "ResetPassword.dc.html", "Reset password", 0),
    ("dashboard", "Dashboard.dc.html", "Dashboard (library)", 1),
    ("dialog-new-book", "Dashboard-NewBook.dc.html", "Dashboard · New book dialog", 1),
    ("settings", "Settings.dc.html", "Settings", 1),
    ("book-chapters", "Book-Chapters.dc.html", "Book · Manuscript (chapters)", 2),
    ("book-chapters-menu", "Book-ChaptersMenu.dc.html", "Book · Manuscript overflow menu", 2),
    ("book-editor", "Book-Editor.dc.html", "Book · Editor + feedback rail", 2),
    ("book-find", "Book-Find.dc.html", "Book · Find & replace", 2),
    ("book-editor-light", "Book-Editor-Light.dc.html", "Book · Editor (light theme)", 2),
    ("book-typography", "Book-Typography.dc.html", "Book · Typography", 2),
    ("book-notes-tree", "Book-NotesTree.dc.html", "Book · Notes (tree)", 3),
    ("book-notes-timeline", "Book-NotesTimeline.dc.html", "Book · Notes (timeline)", 3),
    ("book-note-editor", "Book-NoteEditor.dc.html", "Book · Note editor", 3),
    ("book-calendar", "Book-Calendar.dc.html", "Book · Calendar", 3),
    ("book-beta-readers", "Book-BetaReaders.dc.html", "Book · Beta readers", 4),
    ("sheet-beta-link", "Sheet-BetaLink.dc.html", "Sheet · Create beta link", 4),
    ("book-history", "Book-History.dc.html", "Book · Version history", 4),
    ("sheet-export", "Sheet-Export.dc.html", "Sheet · Export", 4),
    ("sheet-book-settings", "Sheet-BookSettings.dc.html", "Sheet · Book settings", 4),
    ("reader-welcome", "Reader-Welcome.dc.html", "Reader · Welcome", 5),
    ("reader-contents", "Reader-Contents.dc.html", "Reader · Contents drawer", 5),
    ("reader-chapter", "Reader-Chapter.dc.html", "Reader · Chapter page", 5),
    ("reader-preview", "Reader-Preview.dc.html", "Reader · Author preview", 5),
    ("m-dashboard", "Phone-Dashboard.dc.html", "Phone · Dashboard", 6),
    ("m-book", "Phone-BookDrawer.dc.html", "Phone · Book sidebar drawer", 6),
    ("m-editor", "Phone-Editor.dc.html", "Phone · Editor", 6),
    ("m-reader", "Phone-Reader.dc.html", "Phone · Reader", 6),
]
ROW_TITLES = ["Sign in", "Library & account", "Book · writing", "Book · notes", "Book · sharing & history", "Reader (beta readers)", "Phone"]

TEMPLATE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>{title}</title>
<script src="./support.js"></script>
<link rel="stylesheet" href="./plotweb.css">{extra}
</head>
<body>
<x-dc>
<helmet>
<link rel="stylesheet" href="{fonts}">
<style>
body{{margin:0}}
</style>
</helmet>
<div style="{root}">
{body}
</div>
</x-dc>
<script type="text/x-dc" data-dc-script data-props='{{"$preview":{{"width":{w},"height":{h}}}}}'>
class Component extends DCLogic {{
renderVals() {{
return {{}};
}}
}}
</script>
</body>
</html>
"""

boards, order, notes = {}, [], {}
GAP_X, ROW_PITCH, TITLE_GAP = 80, 900 + 120 + 280, 260
row_x = {}
for cap, fname, title, row in BOARDS:
    d = caps[cap]
    w, h = d["vw"], d["vh"]
    phone = w < 768
    root = (f"width: {w}px; height: {h}px; overflow: hidden; position: relative"
            if phone else "width: 100%; height: 100vh; overflow: hidden; position: relative")
    extra = '\n<link rel="stylesheet" href="./plotweb-light.css">' if cap.endswith("-light") else ""
    src = TEMPLATE.format(title=html.escape(title), extra=extra, fonts=FONTS.replace("&", "&amp;"),
                          root=root, body=clean_body(d["body"]), w=w, h=h)
    open(os.path.join(PROJ, fname), "w").write(src)
    x = row_x.get(row, 0)
    y = row * ROW_PITCH
    entry = {"x": x, "y": y, "w": w, "h": h, "title": title}
    if not phone:
        entry["expand"] = "fill"
    boards[fname] = entry
    order.append(fname)
    row_x[row] = x + w + GAP_X

for i, t in enumerate(ROW_TITLES):
    notes[f"row{i}"] = {"x": 0, "y": i * ROW_PITCH - TITLE_GAP, "text": t, "kind": "title1", "maxW": row_x[i] - GAP_X}

notes["howto"] = {
    "x": -760, "y": 0, "w": 640, "fill": "teal", "size": "m",
    "text": ("How this canvas works\n\n"
             "Every artboard is a snapshot of the real PlotWeb UI, captured from the running app (dark theme unless noted) "
             "with demo data, so the markup and classes match the Rust/rinch source.\n\n"
             "All artboards share project/plotweb.css: the design tokens (--pw-*, --rinch-*) sit in its :root blocks at the top. "
             "Change a token there and every page follows. plotweb-light.css holds the light-theme overrides.\n\n"
             "Desktop artboards are fluid (1440 wide here). Phone artboards are the same CSS at 390 px, so the app's own "
             "max-width: 768px rules apply.\n\n"
             "Static snapshots: buttons don't do anything. To try a change, edit an artboard or the stylesheet here, then port it to "
             "plotweb-web/src."),
}

index = {
    "v": 3,
    "createdOnFiles": {"v": 1, "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")},
    "title": "PlotWeb — All Pages",
    "launch": {"view": "canvas"},
    "pages": [],
    "boards": boards,
    "order": order,
    "notes": notes,
    "designSystems": [],
}
json.dump(index, open(os.path.join(PROJ, "canvas.json"), "w"), indent=1)
for f in sorted(os.listdir(PROJ)):
    print(f, os.path.getsize(os.path.join(PROJ, f)))
