import { test, expect, Page } from "@playwright/test";
import {
  createBetaLink,
  createBook,
  importChapters,
  openBetaReadersPane,
  openChapter,
  openFeedbackSidebar,
  registerNewUser,
} from "./helpers";

/**
 * Beta feedback coverage.
 *
 * Two flows are exercised end-to-end:
 *
 *  1. A public beta reader (no account, fresh browser context — the author's
 *     session cookie is absent) opens `/read/{token}`, selects a phrase in the
 *     prose, and submits a comment. We assert the comment is *persisted* on the
 *     server, not just optimistically shown.
 *
 *  2. The author replies to a seeded feedback item from the in-editor feedback
 *     sidebar, driving the reply textarea with real keystrokes: **Enter** makes
 *     a new line, **Ctrl+Enter** or the button sends.
 */

const READER_ORIGIN = "http://localhost:3000";

// Distinctive prose with an easily-locatable, punctuation-free target phrase.
const PROSE =
  "The moonlight fell across the silver lake and nobody spoke a single word that night.";
const TARGET_PHRASE = "silver lake";

/**
 * Drive a real text selection inside the reader's `#reader-content`, then
 * dispatch the same `mouseup` the app listens for.
 *
 * The reader can't be selected with a mouse drag reliably: `.reader-content` is
 * laid out in transformed CSS columns (paginated), so the target phrase is often
 * translated off-screen. Instead we build a DOM `Range` over the exact text node
 * that holds the phrase, install it as the window selection, and dispatch a
 * bubbling `mouseup` on the phrase's parent `<p>` — which is what the reader's
 * document-level `mouseup` handler keys off of (it reads `window.getSelection()`
 * and checks `target.closest('#reader-content')`).
 */
async function selectPhraseInReader(page: Page, phrase: string) {
  await page.evaluate((phrase) => {
    const root = document.querySelector("#reader-content");
    if (!root) throw new Error("#reader-content not found");
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node: Node | null;
    let hit: { node: Text; idx: number } | null = null;
    while ((node = walker.nextNode())) {
      const idx = (node.textContent ?? "").indexOf(phrase);
      if (idx >= 0) {
        hit = { node: node as Text, idx };
        break;
      }
    }
    if (!hit) throw new Error("phrase not found in reader content: " + phrase);

    const range = document.createRange();
    range.setStart(hit.node, hit.idx);
    range.setEnd(hit.node, hit.idx + phrase.length);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);

    const rect = range.getBoundingClientRect();
    const target = hit.node.parentElement!;
    target.dispatchEvent(
      new MouseEvent("mouseup", {
        bubbles: true,
        cancelable: true,
        clientX: rect.left + rect.width / 2,
        clientY: rect.top,
      }),
    );
  }, phrase);
}

test("beta reader submits feedback on a selected text range, and it persists", async ({
  page,
  browser,
}) => {
  // ── Author: book + chapter with known prose + a beta link ────────────────
  await registerNewUser(page);
  const bookId = await createBook(page, "Beta Feedback Novel");
  // Known prose, by import: deterministic, readable by the reader, and made on the
  // server in every mode (a device-made chapter reaches a project-backed book's server
  // only with its next sync, after which REST cannot write its body).
  await importChapters(page, bookId, [{ title: "Chapter One", paragraphs: [PROSE] }]);

  const token = await createBetaLink(page, bookId, "Alice");

  // The chapter id, straight from the public beta view.
  const viewResp = await page.request.get(`/api/beta/${token}`);
  const view = (await viewResp.json()) as { chapters: Array<{ id: string }> };
  const chapterId = view.chapters[0].id;

  // ── Reader: fresh context (no author cookie) proves the public path ──────
  const readerContext = await browser.newContext({ baseURL: READER_ORIGIN });
  const reader = await readerContext.newPage();
  try {
    await reader.goto(`/read/${token}`);

    // Contents is opened on demand now (no permanent sidebar) — open it from
    // the header, then pick the chapter and wait for its prose to render.
    await reader.locator(".reader-topbar .rinch-action-icon").first().click();
    await reader.locator(".reader-chapter-item", { hasText: "Chapter One" }).click();
    await expect(reader.locator("#reader-content")).toContainText(TARGET_PHRASE);

    // Select the phrase → the feedback tooltip pops.
    await selectPhraseInReader(reader, TARGET_PHRASE);
    await expect(reader.locator(".feedback-tooltip.visible")).toBeVisible();

    // Type a comment and submit.
    const comment = "This imagery is gorgeous — keep it.";
    await reader.locator("#feedback-tooltip-textarea").fill(comment);
    await reader
      .locator(".feedback-tooltip-actions")
      .getByRole("button", { name: "Submit" })
      .click();

    // Persisted server-side (not just an optimistic UI insert).
    await expect
      .poll(async () => {
        const resp = await reader.request.get(`/api/beta/${token}/feedback`);
        const list = (await resp.json()) as Array<{
          comment: string;
          selected_text: string;
          chapter_id: string;
        }>;
        return list.some(
          (f) =>
            f.comment === comment &&
            f.selected_text === TARGET_PHRASE &&
            f.chapter_id === chapterId,
        );
      })
      .toBe(true);

    // It is underlined where the words are, right after the submit, no reload needed.
    const mark = reader.locator("mark.rd-mark", { hasText: TARGET_PHRASE });
    await expect(mark).toBeVisible();
    await expect(reader.locator(".feedback-tooltip.visible")).toHaveCount(0);

    // Pressing it shows the comment in the sidebar (reader-feedback.spec.ts has the rest).
    await mark.click();
    const card = reader.locator(".reader-fb .reader-fb-card");
    await expect(card.locator(".reader-fb-quote")).toContainText(TARGET_PHRASE);
    await expect(card.locator(".reader-fb-comment")).toContainText(comment);
  } finally {
    await readerContext.close();
  }
});

test("author reply: Enter makes a new line, Ctrl+Enter or the button sends", async ({ page }) => {
  // ── Author: book + chapter + beta link ───────────────────────────────────
  await registerNewUser(page);
  const bookId = await createBook(page, "Reply Keys Novel");
  // Known prose, by import: deterministic, readable by the reader, and made on the
  // server in every mode (a device-made chapter reaches a project-backed book's server
  // only with its next sync, after which REST cannot write its body).
  await importChapters(page, bookId, [{ title: "Chapter One", paragraphs: [PROSE] }]);

  const token = await createBetaLink(page, bookId, "Bob");

  const viewResp = await page.request.get(`/api/beta/${token}`);
  const view = (await viewResp.json()) as { chapters: Array<{ id: string }> };
  const chapterId = view.chapters[0].id;

  // ── Seed one feedback item via the public API (UI submit is covered above) ─
  const seed = await page.request.post(`/api/beta/${token}/feedback`, {
    data: {
      chapter_id: chapterId,
      selected_text: TARGET_PHRASE,
      context_block: PROSE,
      comment: "Is the lake symbolic here?",
    },
  });
  expect(seed.ok()).toBeTruthy();

  // Reload the book so the on-mount feedback fetch picks up the seeded item,
  // then open the editor for that chapter (the feedback toggle only appears
  // when the book has feedback and a chapter editor is active).
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Chapter One");
  await openFeedbackSidebar(page);

  const item = page.locator(".editor-feedback-sidebar .feedback-card");
  await expect(item).toContainText("Is the lake symbolic here?");
  const textarea = item.locator(".feedback-reply-input textarea");
  const replies = item.locator(".feedback-reply");

  // No replies yet.
  await expect(replies).toHaveCount(0);

  const persisted = async () =>
    ((await (await page.request.get(`/api/books/${bookId}/feedback`)).json()) as { replies: { content: string }[] }[])[0].replies
      .map((r) => r.content);
  const height = async () => (await textarea.boundingBox())!.height;

  // Enter is a line of the reply, and the field grows with it.
  const one = await height();
  await textarea.click();
  await textarea.pressSequentially("line one");
  await textarea.press("Enter");
  await textarea.press("Enter");
  await textarea.pressSequentially("line two");
  await textarea.press("Enter");
  await expect(textarea).toHaveValue("line one\n\nline two\n");
  expect(await height()).toBeGreaterThan(one + 20);
  await expect(item).toContainText("Ctrl+Enter to send");
  await expect(replies).toHaveCount(0);
  expect(await persisted()).toEqual([]);

  // Sent as it was written but for the blank lines at its ends, once, and shown in its lines.
  await textarea.press("Control+Enter");
  await textarea.press("Control+Enter");
  await expect(replies).toHaveCount(1);
  expect(await replies.first().innerText()).toMatch(/: line one\n\nline two$/);
  await expect(textarea).toHaveValue("");
  await expect.poll(height).toBe(one);
  expect(await persisted()).toEqual(["line one\n\nline two"]);

  // Nothing but blanks is not sent; one that could not be is in the field again, before
  // what was begun meanwhile.
  await textarea.fill(" \n ");
  await textarea.press("Control+Enter");
  await expect(textarea).toHaveValue(" \n ");
  await page.route("**/replies", async (route) => {
    await new Promise((r) => setTimeout(r, 1000));
    await route.abort();
  });
  await textarea.fill("Lost?");
  await item.locator(".feedback-reply-input button").click();
  await textarea.fill("Next");
  await expect(textarea).toHaveValue("Lost?\n\nNext");
  await page.unroute("**/replies");
  expect(await persisted()).toHaveLength(1);

  // The Beta readers pane has the same field, and shows the same lines.
  await openBetaReadersPane(page);
  const listed = page.locator(".feedback-card", { hasText: "Is the lake symbolic here?" }).last();
  expect(await listed.locator(".feedback-reply").first().innerText()).toMatch(/: line one\n\nline two$/);
  await listed.locator("textarea").fill("From here");
  await listed.locator("textarea").press("Control+Enter");
  await expect.poll(persisted).toEqual(["line one\n\nline two", "From here"]);
});

test("two readers of one manuscript: each hears only their own comments live, the author both", async ({
  page,
  browser,
}) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Two Readers Novel");
  await importChapters(page, bookId, [{ title: "Chapter One", paragraphs: [PROSE] }]);
  const tokens = { Mara: await createBetaLink(page, bookId, "Mara"), Jon: await createBetaLink(page, bookId, "Jon") };
  const view = (await (await page.request.get(`/api/beta/${tokens.Mara}`)).json()) as {
    chapters: Array<{ id: string }>;
  };
  const post = async (who: "Mara" | "Jon", quote: string, comment: string) => {
    const r = await page.request.post(`/api/beta/${tokens[who]}/feedback`, {
      data: { chapter_id: view.chapters[0].id, selected_text: quote, context_block: PROSE, comment },
    });
    expect(r.status()).toBe(201);
    return ((await r.json()) as { id: string }).id;
  };

  /** Open `path` in `p` and collect what its feedback socket is sent, once it is open. */
  const listen = async (p: Page, path: string) => {
    const frames: string[] = [];
    const open = p.waitForEvent("websocket", (ws) => ws.url().includes("/feedback/ws"));
    await p.goto(path);
    (await open).on("framereceived", (f) => frames.push(String(f.payload)));
    return frames;
  };
  const contexts = [await browser.newContext(), await browser.newContext()];
  try {
    const [mara, jon] = [await contexts[0].newPage(), await contexts[1].newPage()];
    const heard = {
      author: await listen(page, `/project/${bookId}`),
      mara: await listen(mara, `/read/${tokens.Mara}`),
      jon: await listen(jon, `/read/${tokens.Jon}`),
    };
    for (const reader of [mara, jon]) {
      await reader.locator(".reader-topbar .rinch-action-icon").first().click();
      await reader.locator(".reader-chapter-item", { hasText: "Chapter One" }).click();
      await expect(reader.locator("#reader-content")).toContainText(TARGET_PHRASE);
    }

    // Mara's comment and the author's answer, then Jon's: once Jon has heard his own,
    // anything of Mara's sent to him would have arrived before it.
    const id = await post("Mara", TARGET_PHRASE, "Only for the author.");
    const answer = await page.request.post(`/api/books/${bookId}/feedback/${id}/replies`, {
      data: { content: "Between us." },
    });
    expect(answer.ok()).toBeTruthy();
    await post("Jon", "single word", "Mine.");

    await expect.poll(() => heard.jon.join()).toContain("Mine.");
    await expect.poll(() => heard.mara.join()).toContain("Between us.");
    await expect.poll(() => heard.author.join()).toContain("Mine.");
    expect(heard.author.join()).toContain("Only for the author.");
    expect(heard.jon.join()).not.toMatch(/Mara|Only for the author|Between us/);
    expect(heard.mara.join()).not.toMatch(/Jon|Mine\./);

    // On the page: a mark under each reader's own quote only.
    await expect(jon.locator("mark.rd-mark")).toHaveText(["single word"]);
    await expect(mara.locator("mark.rd-mark")).toHaveText([TARGET_PHRASE]);
  } finally {
    for (const c of contexts) await c.close();
  }
});

/** One MCP `tools/call` from inside the page, with only the bearer token (no cookie). */
async function mcpCall(page: Page, token: string, name: string, args: Record<string, unknown>) {
  return page.evaluate(
    async ({ token, name, args }) => {
      const r = await fetch("/api/mcp", {
        method: "POST",
        credentials: "omit",
        headers: {
          Authorization: "Bearer " + token,
          "Content-Type": "application/json",
          Accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "tools/call",
          params: { name, arguments: args },
        }),
      });
      return { status: r.status, body: await r.json() };
    },
    { token, name, args },
  );
}

test("an AI agent's review comment shows in the author's rail, marked as the agent's", async ({
  page,
}) => {
  await registerNewUser(page);
  const bookId = await createBook(page, "Agent Review Novel");
  // Known prose, by import: deterministic, readable by the reader, and made on the
  // server in every mode (a device-made chapter reaches a project-backed book's server
  // only with its next sync, after which REST cannot write its body).
  await importChapters(page, bookId, [{ title: "Chapter One", paragraphs: [PROSE] }]);
  const chapters = (await (
    await page.request.get(`/api/books/${bookId}/chapters`)
  ).json()) as Array<{ id: string }>;
  const chapterId = chapters[0].id;

  // A token, minted over the session the way the Settings page does.
  const minted = await page.request.post("/api/tokens", {
    data: { label: "Claude Code", book_ids: [bookId] },
  });
  expect(minted.ok()).toBeTruthy();
  const token = ((await minted.json()) as { token: string }).token;

  // A made-up quote is refused and stores nothing…
  const bad = await mcpCall(page, token, "add_review_comment", {
    book_id: bookId,
    chapter_id: chapterId,
    quote: "golden lake",
    comment: "nope",
  });
  expect(bad.status).toBe(200);
  expect(bad.body.result.isError).toBe(true);

  // …a real one lands.
  const comment = "Consider a stronger verb than 'fell'.";
  const ok = await mcpCall(page, token, "add_review_comment", {
    book_id: bookId,
    chapter_id: chapterId,
    quote: TARGET_PHRASE,
    comment,
  });
  expect(ok.status).toBe(200);
  expect(ok.body.result.isError).toBe(false);
  const feedbackId = JSON.parse(ok.body.result.content[0].text).feedback_id as string;
  const reply = await mcpCall(page, token, "reply_to_feedback", {
    book_id: bookId,
    feedback_id: feedbackId,
    comment: "Or cut the clause entirely.",
  });
  expect(reply.body.result.isError).toBe(false);

  // Without a token the endpoint does not answer.
  const anon = await page.evaluate(async () => {
    const r = await fetch("/api/mcp", {
      method: "POST",
      headers: { "Content-Type": "application/json", Accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
    });
    return r.status;
  });
  expect(anon).toBe(401);

  // The author's rail shows it like a reader's comment, with the agent marker.
  await page.goto(`/book/${bookId}`);
  await openChapter(page, "Chapter One");
  await openFeedbackSidebar(page);
  const card = page.locator(".editor-feedback-sidebar .feedback-card", { hasText: comment });
  await expect(card).toBeVisible();
  await expect(card.locator(".feedback-reader-name")).toContainText("Claude Code");
  await expect(card.locator(".feedback-reader-name .feedback-agent-mark")).toHaveText("AI");
  await expect(card.locator(".feedback-quote")).toContainText(TARGET_PHRASE);
  const agentReply = card.locator(".feedback-reply", { hasText: "Or cut the clause entirely." });
  await expect(agentReply).toBeVisible();
  await expect(agentReply.locator(".feedback-reply-author.agent .feedback-agent-mark")).toHaveText("AI");
});
