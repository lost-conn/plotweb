import { execFileSync } from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { Page } from "@playwright/test";

/**
 * Unsent work from a PlotWeb older than P7d, put into this browser's store.
 *
 * Those builds edited a book on its `book:` document, offline too, so a device can hold
 * such an edit it never sent; this build must still carry it into the book's project (the
 * replay). It shows a book on `book:` read-only, though, so a spec cannot make the edit
 * by clicking. It takes the stored document out of IndexedDB instead, edits it with the
 * functions the old client ran (`crates/plotweb-crdt/examples/legacy_edit.rs`, built by
 * `scripts/run-test-server.sh`), and puts it back marked unsent.
 *
 * Leaves the page on `/health`, which is this origin without the app; go on from there.
 */

// Where cargo put it: `CARGO_TARGET_DIR` when set (a relative one is the repo root's,
// as cargo reads it from there), else the repo's own `target/`.
const REPO_ROOT = path.join(__dirname, "..", "..");
const TOOL = path.join(
  path.resolve(REPO_ROOT, process.env.CARGO_TARGET_DIR || "target"),
  "debug",
  "examples",
  "legacy_edit",
);

/** The stored pieces of `doc`: its live generation's snapshot, then its deltas. */
async function stored(page: Page, doc: string): Promise<{ generation: string; pieces: Array<[string, string]> }> {
  return page.evaluate(
    (doc) =>
      new Promise((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const docs = open.result.transaction("docs").objectStore("docs");
          const got: Array<[string, Uint8Array]> = [];
          const cursor = docs.openCursor(IDBKeyRange.bound(`${doc}/`, `${doc}/￿`));
          cursor.onerror = () => reject(cursor.error);
          cursor.onsuccess = () => {
            const at = cursor.result;
            if (at) {
              got.push([String(at.key), new Uint8Array(at.value)]);
              at.continue();
              return;
            }
            open.result.close();
            const manifest = got.find(([k]) => k === `${doc}/manifest`);
            if (!manifest) return reject(new Error(`${doc} is not on this device: ${got.map(([k]) => k)}`));
            const generation = new TextDecoder().decode(manifest[1]);
            const base64 = (b: Uint8Array) => btoa(Array.from(b, (c) => String.fromCharCode(c)).join(""));
            resolve({
              generation,
              pieces: got
                .filter(([k]) => k === `${doc}/${generation}/snapshot` || k.startsWith(`${doc}/${generation}/delta/`))
                .map(([k, v]) => [k, base64(v)] as [string, string]),
            });
          };
        };
      }),
    doc,
  );
}

/** Replace `doc` with `bytes` as one snapshot, and mark it unsent. */
async function putUnsent(page: Page, bookId: string, doc: string, generation: string, bytes: string) {
  await page.evaluate(
    ({ bookId, doc, generation, bytes }) =>
      new Promise<void>((resolve, reject) => {
        const open = indexedDB.open("plotweb");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction("docs", "readwrite");
          const docs = tx.objectStore("docs");
          const raw = Uint8Array.from(atob(bytes), (c) => c.charCodeAt(0));
          docs.delete(IDBKeyRange.bound(`${doc}/${generation}/delta/`, `${doc}/${generation}/delta/￿`));
          docs.put(raw, `${doc}/${generation}/snapshot`);
          docs.put(new TextEncoder().encode(bookId), `_unsent/${doc}`);
          tx.onerror = () => reject(tx.error);
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
        };
      }),
    { bookId, doc, generation, bytes },
  );
}

async function edit(page: Page, bookId: string, doc: string, args: string[]) {
  await page.goto("/health");
  const { generation, pieces } = await stored(page, doc);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "plotweb-legacy-"));
  try {
    let n = 0;
    for (const [key, bytes] of pieces) {
      const name = key.endsWith("/snapshot") ? "snapshot" : `delta-${String(n++).padStart(6, "0")}`;
      fs.writeFileSync(path.join(dir, name), Buffer.from(bytes, "base64"));
    }
    execFileSync(TOOL, [dir, ...args], { stdio: ["ignore", "ignore", "pipe"] });
    const out = fs.readFileSync(path.join(dir, "out")).toString("base64");
    await putUnsent(page, bookId, doc, generation, out);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** An unsent reorder of a book on `book:`: its chapters, by id, in their new order. */
export async function legacyReorder(page: Page, bookId: string, chapterIds: string[]) {
  await edit(page, bookId, `book:${bookId}`, ["order", ...chapterIds]);
}

/** An unsent paragraph at the end of a chapter this device has opened. */
export async function legacyParagraph(page: Page, bookId: string, chapterId: string, text: string) {
  await edit(page, bookId, `chapter:${chapterId}`, ["append", text]);
}

/**
 * Unsent text at the end of a chapter's first paragraph, as a PlotWeb newer than this one
 * would store it: under a mark this build does not know, so it cannot open the document.
 */
export async function newerParagraph(page: Page, bookId: string, chapterId: string, text: string) {
  await edit(page, bookId, `chapter:${chapterId}`, ["newer", text]);
}

/**
 * Unsent text at the end of a chapter's first paragraph in a text preset ("" for none),
 * without the UI: for a chapter that is not open, or a preset the project does not list.
 */
export async function presetText(page: Page, bookId: string, chapterId: string, text: string, preset: string) {
  await edit(page, bookId, `chapter:${chapterId}`, ["marked", text, preset]);
}

/** One of the project's text presets, made or changed ("" for no font or no size), left unsent. */
export async function setPreset(page: Page, bookId: string, id: string, font: string, size: string) {
  await edit(page, bookId, `project:${bookId}`, ["preset", id, font, size]);
}

/**
 * A second manuscript in the book's project, holding one scene whose POV is the note
 * `povNoteId` (P8c). Nothing in the UI makes a second manuscript yet (P9 will), so this
 * makes it with the project operations the client runs and leaves it unsent, for the
 * client to push when the book next opens. Not legacy work: it only borrows the tool.
 */
export async function secondManuscript(
  page: Page,
  bookId: string,
  ms: { id: string; title: string },
  scene: { id: string; title: string },
  povNoteId: string,
) {
  await edit(page, bookId, `project:${bookId}`, ["manuscript", ms.id, ms.title, scene.id, scene.title, povNoteId]);
}

/**
 * A long outline at the end of the book's manuscript: three parts of three chapters of four
 * scenes ("Dawn boat 1" … "Nobody on the slip 36"), with synopses, POVs and statuses. As
 * [`secondManuscript`], left unsent for the client to push.
 */
export async function longOutline(page: Page, bookId: string, povNoteId: string) {
  const salt = Math.floor(Math.random() * 0xffffffff).toString(16).padStart(8, "0");
  await edit(page, bookId, `project:${bookId}`, ["outline", salt, povNoteId]);
}
