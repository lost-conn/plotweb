# Design canvas capture

Rebuilds the Claude Design canvas **"PlotWeb — All Pages"**
(<https://claude.ai/artifact/7FFJjNGAXZ6PwCEa8ZTfDv>) from the running app.

The canvas has 30 artboards. Each one is a snapshot of a real page, made by saving the page's DOM and the stylesheet rules
rinch injected. Every artboard links the same `plotweb.css` (design tokens at the top) and nothing is redrawn by hand.
So after a UI change, re-run the capture and republish the canvas; don't patch artboards by hand.

| File | What it does |
|------|--------------|
| `serve.sh` | `trunk build`s the SPA and runs `plotweb-server` on :3000 over throwaway stores in `.run/` (never your real `plotweb.db` / `data/`). `--fresh` wipes them. |
| `seed.sh` | Seeds that server over REST: a `designer` user with a generated password (written to `pass.txt`, gitignored), three books, the chapters in `manuscript.md` (imported, the only way to get chapter bodies in), notes, a beta link "Ada", and two reader comments. Writes `ids.env` (book, chapter and beta-token ids). |
| `manuscript.md` | Original demo prose (3 chapters) for the seeded book "The Frozen Canal". |
| `server.py` | Local sink on `127.0.0.1:8124`: `GET` serves `capture.js`, `POST /<name>` writes `out/<name>`. |
| `capture.js` | Defines `window.__cap(name)` in the page. It collects every CSSOM rule and clones `<body>`, dropping `display:none` subtrees, comments and scripts, and copying live form values into attributes. It then posts the result to the sink. |
| `build_canvas.py` | Turns `out/*.json` into `canvas/project/`: `canvas.json` (board layout, row titles, how-to note), `plotweb.css` (all captures' rules, order-preserving union, `:root` tokens pretty-printed first), `plotweb-light.css` (the two light-theme `:root` blocks), and one `.dc.html` per artboard. |

## Rebuilding

```bash
./serve.sh --fresh          # terminal 1; wait for "PlotWeb server running"
./seed.sh                   # terminal 2
python3 server.py           # terminal 3 (capture sink)
```

Then open `http://127.0.0.1:3000` in a browser you can run JS in (the Claude desktop browser pane, Playwright,
or plain DevTools). Sign in as `designer` with the password in `pass.txt`. Visit each state below and run this in the page:

```js
eval(await (await fetch('http://127.0.0.1:8124/c.js')).text()); await window.__cap('book-editor')
```

Use **1440×900** for desktop captures and **390×844** for `m-*` captures. The artboard size comes from the viewport at
capture time.

| Capture name | State to put the app in |
|--------------|-------------------------|
| `login`, `register`, `forgot`, `reset` | Signed out: the login page, then its "Create account" / "Forgot password" links; `reset` is the reset-password page |
| `dashboard` | Library after sign-in |
| `dialog-new-book` | Dashboard → New book |
| `settings` | Dashboard gear |
| `book-chapters` | Open "The Frozen Canal", Manuscript pane with no chapter open |
| `book-chapters-menu` | Same, manuscript ⋮ overflow menu open |
| `book-editor` | Chapter 1 open, feedback rail showing Ada's two comments |
| `book-find` | Editor with find & replace open |
| `book-editor-light` | Editor after the theme toggle in the tool strip (**must** be the same view as `book-editor`, because the light CSS is computed as the difference between the two) |
| `book-typography` | Tool strip → typography |
| `book-notes-tree`, `book-notes-timeline` | Notes pane, Tree view / Timeline view |
| `book-note-editor` | A note open (e.g. Mira Okonjo) |
| `book-calendar` | Calendar pane |
| `book-beta-readers` | Tool strip → beta readers |
| `sheet-beta-link` | Beta readers → create link sheet |
| `book-history` | Tool strip → history |
| `sheet-export` | Manuscript ⋮ → Export |
| `sheet-book-settings` | Book settings sheet |
| `reader-welcome`, `reader-contents`, `reader-chapter` | `/beta/<TOKEN from ids.env>`: welcome screen, contents drawer open, chapter 1 |
| `reader-preview` | Tool strip → preview (author's reader preview) |
| `m-dashboard`, `m-book`, `m-editor`, `m-reader` | At 390×844: dashboard, book with the sidebar drawer open, editor, beta reader chapter |

Then build:

```bash
python3 build_canvas.py     # writes canvas/project/
```

Adding or renaming a page means editing the `BOARDS` list (capture, file, title, row) and `ROW_TITLES` in
`build_canvas.py`. A capture that `BOARDS` doesn't name is ignored. A name listed in `BOARDS` with no capture fails.

## Publishing

Use the Claude artifacts MCP tools, or ask Claude to "republish the design canvas from design/canvas-capture":

- The canvas is the Design-type artifact with slug `32940f99-b7be-4f86-a279-139768831575`.
- Republish every file in `canvas/project/` with `publish_files`, giving each one `as: project/<file>`, in patch mode,
  with the current `base_version`.
- `support.js` comes from the Design type, so don't send it.
- The logo is the uploaded asset `/_blob/9853aff5323c2f4fb9cc4d7ecfcf41d1` (`LOGO` in `build_canvas.py`). If you publish
  to a new artifact, upload `plotweb-web/assets/logo.png` again and update that constant.

Any changes made by hand on the canvas are overwritten by a republish. Port them into `plotweb-web/src` first.

## Known gaps

- The artboards are static: no interactivity.
- The note editor's body is empty, because synthetic typing into it doesn't land.
- The calendar is cut off at the 900 px viewport.
- The theme toggle doesn't carry to the dashboard, so there is only one light artboard.
- Dev-only pages (theme preview, experimental test pages) are left out.
