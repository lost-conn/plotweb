import * as fs from "fs";
import * as path from "path";

/**
 * Which server this run is against (`scripts/run-test-server.sh`).
 *
 * By default none of the server's switches is set: every book is project-backed with its
 * binder on, as production is. `npm run test:flips` starts a server whose two lists are
 * files, so a spec can move a book between its old document and its project, or take its
 * binder away. `npm run test:git` starts one on which no book can have a project.
 */
export const FLIPS = process.env.PLOTWEB_E2E_MODE === "flips";
export const GIT = process.env.PLOTWEB_E2E_MODE === "git";
export const NEEDS_FLIPS = "moves books through the switch files: run `npm run test:flips`";
export const NEEDS_GIT = "needs a server whose books cannot be projects: run `npm run test:git`";

/** The throwaway state directory the launch script published. */
export function stateDir(): string {
  return fs.readFileSync(path.join(__dirname, "..", ".e2e-state"), "utf8").trim();
}

function write(list: "projects-books" | "binder-books", text: string) {
  fs.writeFileSync(path.join(stateDir(), list), text);
}

/** Let these accounts, by id, read the reports inbox (`PLOTWEB_INBOX_ACCOUNTS`). */
export function inboxAccounts(...ids: string[]) {
  fs.writeFileSync(path.join(stateDir(), "inbox-accounts"), ids.join("\n"));
}

/** Make `bookId` project-backed, and no other book (`PLOTWEB_PROJECTS_BOOKS`). */
export function projectOn(bookId: string) {
  write("projects-books", `off\n${bookId}\n`);
}

/** No book is project-backed: each goes back to its `book:` document (the rollback). */
export function projectsOff() {
  write("projects-books", "off\n");
}

/** No binder for a book that has not had one (`PLOTWEB_BINDER_BOOKS=off`). */
export function bindersOff() {
  write("binder-books", "off\n");
}

/** The binder for every project-backed book again. */
export function bindersOn() {
  write("binder-books", "*\n");
}
