/** Exercise the shared Wiki against the daemon's real JSON shapes. */
declare function require(name: string): any;
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/projects/cadence/context" });
// Response blobs, FileReader and object URLs share this browser fixture realm.
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "SVGElement", "navigator", "MutationObserver", "Event", "MouseEvent", "KeyboardEvent", "FileReader", "URL", "location", "history", "sessionStorage"]) {
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
}
for (const name of ["addEventListener", "removeEventListener"]) Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const moduleLoader = require("module");
const originalRequire = moduleLoader.prototype.require;
moduleLoader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof import("react");
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
const Wiki = (require("../src/features/wiki/Wiki") as typeof import("../src/features/wiki/Wiki")).default;
const Context = (require("../src/features/projects/Context") as typeof import("../src/features/projects/Context")).default;
const UploadPane = (require("../src/features/wiki/UploadPane") as typeof import("../src/features/wiki/UploadPane")).default;
const FolderPane = (require("../src/features/wiki/FolderPane") as typeof import("../src/features/wiki/FolderPane")).default;
const { WikiScopeContext } = require("../src/features/wiki/shared") as typeof import("../src/features/wiki/shared");
const { navigate } = require("../src/lib/useLocation") as typeof import("../src/lib/useLocation");
const { wiki, WikiError } = require("../src/features/wiki/api") as typeof import("../src/features/wiki/api");
const { draftKey, stashDraft } = require("../src/features/wiki/editor") as typeof import("../src/features/wiki/editor");
const requests: string[] = [];
const pendingManaged = new Map<string, (response: Response) => void>();
const emptyFolders: Record<string, true> = { "projects/no-files": true, "projects/managed-only": true, "projects/unavailable": true, "projects/classic-only": true };
const imageFetchRequests: { path: string; headers: HeadersInit }[] = [];
const writes: { path?: string; from?: string; to?: string; text?: string; if_rev?: string }[] = [];
let conflict = false;
let holdSave = false;
let finishSave: (() => void) | null = null;
let unavailable = false;
let missing = false;
let hostedHistory = false;
const pagePath = "projects/cadence/README.md";
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), "http://localhost");
  requests.push(url.pathname + url.search);
  const path = url.searchParams.get("path") ?? "";
  if (init?.method === "PUT" || init?.method === "POST") {
    const body = JSON.parse(String(init.body));
    writes.push(body);
    if (conflict) return json({ conflict: "if_rev", current_rev: "newer-rev", path: body.path });
    if (holdSave) await new Promise<void>((resolve) => { finishSave = resolve; });
    return json({ path: body.path, rev: "saved-rev", committed: true });
  }
  if (unavailable) return json({ error: "This board needs a session" }, 403);
  if (url.pathname === "/api/wiki/managed-files") {
    // This test harness targets ES2023, before Promise.withResolvers.
    return new Promise<Response>((resolve) => { pendingManaged.set(path, resolve); });
  }
  if (url.pathname.endsWith("/ls")) {
    if (path.endsWith(".md") || path.endsWith(".png")) return json({ error: "a file, not a directory" }, 400);
    if (missing) return json({ error: `wiki ls '${path}': no such directory` }, 400);
    if (Object.hasOwn(emptyFolders, path)) return json({ path, entries: [] });
    return json({ path, entries: [{ path: `${path}/README.md`, name: "README.md", kind: "text" }, { path: `${path}/research`, name: "research", kind: "dir" }, { path: `${path}/logo.png`, name: "logo.png", kind: "blob", mime: "image/png" }] });
  }
  if (url.pathname.endsWith("/file") && path.endsWith(".png")) {
    imageFetchRequests.push({ path, headers: init?.headers ?? {} });
    const png = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aYkAAAAASUVORK5CYII="), (byte) => byte.charCodeAt(0));
    return new win.Response(png, { headers: { "Content-Type": "image/png" } });
  }
  if (url.pathname.endsWith("/file")) return json({ path, kind: "text", text: `# Project brief\n\nNotes for ${path}`, rev: "base-rev" });
  if (url.pathname.endsWith("/search")) return json({ matches: [
    { path: pagePath, line: 3, text: "Project brief match" },
    { path: "projects/other/private.md", line: 1, text: "outside project" },
    { path: pagePath, line: 7, text: "Second brief match" },
    { path: pagePath, line: 12, text: "Third brief match" },
    { path: pagePath, line: 15, text: "Fourth brief match" },
  ] });
  if (url.pathname.endsWith("/history")) return json(hostedHistory ? {
    path,
    rev: "own-rev",
    commits: [
      { sha: "own-rev", at: 2, actor: "usr_viewer_fixture", subject: "Own edit" },
      { sha: "other-rev", at: 1, actor: "teammatefixture123", subject: "Team edit" },
    ],
  } : { path, commits: [{ sha: "commit1", at: 1, actor: "master", subject: "Saved project brief" }] });
  throw new Error(`Unexpected request: ${url}`);
};
function assert(value: unknown, what: string): asserts value { if (!value) throw new Error(what); }
const host = document.createElement("div");
document.body.append(host);
const view = createRoot(host);
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
function renderWithNavigation(children: React.ReactNode) {
  view.render(React.createElement(NavigationProvider, { adapter: hostNavigation, children }));
}
const props = { project: "cadence", readOnly: false, actor: "master", onToast: () => {}, navHref: () => "/" };
const flush = async () => { await new Promise((resolve) => setTimeout(resolve, 10)); };
async function render(extra: Partial<typeof props> = {}) { await React.act(async () => { renderWithNavigation(React.createElement(Context, { ...props, ...extra })); await flush(); }); await React.act(flush); }
async function go(href: string) { await React.act(async () => { navigate(href); await flush(); }); await React.act(flush); }
async function run() {
  await render();
  assert(location.search.includes("file=README.md"), "Context opens the project README first");
  assert(host.textContent?.includes("Notes for projects/cadence/README.md"), "raw daemon text renders as Markdown");
  assert(requests.every((url) => !url.endsWith("path=") && !url.includes("path=projects&")), "tree never requests global parents");
  assert(Array.from(host.querySelectorAll("a")).some((link) => link.textContent === "Edit" && link.href.includes("/context?") && link.href.includes("mode=edit")), "Edit stays in the Context tab");
  assert(!host.textContent?.includes("Repository references") && !host.querySelector(".context-references"), "Context contains only the shared Wiki workspace");
  assert(host.querySelectorAll(".wk-document-header").length === 1 && host.querySelectorAll("h1").length === 1, "one document header and title avoid duplicate Context framing");
  const files = Array.from(host.querySelectorAll("button")).find((button) => button.textContent?.trim() === "Project files");
  assert(files?.getAttribute("aria-expanded") === "false", "shared explorer begins collapsed for mobile");
  await React.act(() => files.click());
  assert(files.getAttribute("aria-expanded") === "true", "files disclosure expands");
  const selected = host.querySelector(".wk-tname[aria-current='page']");
  assert(selected instanceof HTMLElement, "selected file is announced as current");
  await React.act(() => selected.click());
  assert(files.getAttribute("aria-expanded") === "false", "choosing a file closes the mobile explorer");
  stashDraft(sessionStorage, { path: pagePath, text: "Draft in this project", baseRev: "base-rev", at: 1 });
  await go("/projects/cadence/context?file=README.md&mode=edit");
  const source = host.querySelector("textarea");
  assert(source?.value === "Draft in this project", "existing Wiki draft recovery works in Context");
  const editorViews = host.querySelector("[aria-label='Editor view']");
  const writeView = editorViews?.querySelector("button:first-child");
  const previewView = editorViews?.querySelector("button:last-child");
  assert(writeView instanceof HTMLElement && previewView instanceof HTMLElement, "mobile editor exposes native view controls");
  await React.act(() => previewView.click());
  assert(previewView.getAttribute("aria-pressed") === "true" && writeView.getAttribute("aria-pressed") === "false", "view switch announces the selected pane");
  assert(host.querySelector("textarea") === source && source.value === "Draft in this project", "preview retains the same textarea and draft");
  assert(host.querySelector(".wk-eprev")?.textContent === "Draft in this project", "preview renders the current unsaved text");
  await React.act(() => writeView.click());
  assert(host.querySelector("textarea") === source && source.value === "Draft in this project", "switching back to Write preserves the draft");
  assert(Array.from(host.querySelectorAll("a")).some((link) => link.textContent === "Back to page") && !host.textContent?.includes("Cancel"), "return action does not imply the retained draft is discarded");
  conflict = true;
  const save = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Save");
  assert(save, "Save control exists");
  await React.act(async () => { save.click(); await flush(); });
  assert(host.textContent?.includes("This page changed since you opened it. Your draft is kept.") && !host.textContent.includes("newer-rev"), "HTTP 200 conflict shows clear copy without an internal revision id");
  assert(source.value === "Draft in this project" && sessionStorage.getItem(draftKey(pagePath)), "a refused save preserves the draft");
  assert(writes[0]?.if_rev === "base-rev", "Save includes the base revision");
  const compare = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Compare changes");
  assert(compare, "conflict offers a clear comparison action");
  await React.act(() => compare.click());
  assert(host.querySelector(".wk-diff")?.textContent?.includes("Draft in this project"), "comparison includes the retained draft");
  const discard = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Discard draft and reload");
  assert(discard, "the draft-discarding action names its consequence");
  await React.act(async () => { discard.click(); await flush(); });
  assert(source.value.includes("Notes for projects/cadence/README.md") && !sessionStorage.getItem(draftKey(pagePath)) && save.disabled, "explicit discard loads the server copy, clears the draft and disables Save");
  await React.act(() => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(source, "Draft in this project");
    source.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  await React.act(() => previewView.click());
  conflict = false;
  holdSave = true;
  await React.act(async () => {
    previewView.dispatchEvent(new win.KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true }));
    source.dispatchEvent(new win.KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true }));
    await flush();
  });
  assert(writes.length === 2, "keyboard save from Preview works and repeated shortcuts send one pending write");
  assert(source.readOnly && save.getAttribute("aria-busy") === "true", "pending save shows progress and protects the submitted text");
  await React.act(async () => { finishSave?.(); await flush(); });
  holdSave = false;
  assert(!sessionStorage.getItem(draftKey(pagePath)) && !location.search.includes("mode=edit"), "a successful save clears the draft and returns to the project page");
  await go("/projects/cadence/context?file=README.md&mode=edit");
  await render({ readOnly: true });
  assert(host.querySelector("textarea")?.readOnly && Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Save")?.disabled, "read-only mode blocks editor and Save");
  await render({ readOnly: false });
  const typing = host.querySelector("textarea");
  assert(typing, "editor still mounted");
  await React.act(() => {
    Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")?.set?.call(typing, "A last second edit");
    typing.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  assert(host.textContent?.includes("Unsaved changes"), "typing marks the draft dirty");
  await go("/projects/cadence/context?mode=search&q=brief");
  assert(sessionStorage.getItem(draftKey(pagePath))?.includes("A last second edit"), "leaving before the debounce preserves the last edit");
  assert(requests.some((url) => url.includes("/search?") && url.includes("path=projects%2Fcadence")), "search requests only this project");
  assert(host.textContent?.includes("Project brief match") && !host.textContent.includes("outside project"), "search results stay inside project");
  assert(host.querySelectorAll(".wk-srow").length === 1 && host.textContent.includes("4 matches"), "search renders one page with a count of its matches");
  assert(host.querySelectorAll(".wk-snip").length === 3 && !host.textContent.includes("Fourth brief match") && host.textContent.includes("1 more match in this file"), "search keeps excerpts compact without hiding the existence of further matches");
  assert(host.querySelector(".wk-sline")?.textContent === "Line 3" && host.querySelector("mark")?.textContent === "brief", "grouped excerpts preserve line numbers and query highlighting");
  const searchForm = host.querySelector(".wk-sinput");
  const searchInput = searchForm?.querySelector("input");
  assert(searchInput?.type === "search" && searchForm?.querySelector("button[type='submit']")?.textContent === "Search", "search has a visible native submit action");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set?.call(searchInput, "research");
    searchInput.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  await React.act(async () => { searchForm.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true })); await flush(); });
  assert(location.search.includes("q=research") && requests.some((url) => url.includes("q=research") && url.includes("path=projects%2Fcadence")), "submitting search updates the URL and keeps project scope");
  await go("/projects/cadence/context?file=README.md&mode=history");
  assert(host.textContent?.includes("Saved project brief"), "real commit log renders");
  assert(!host.textContent?.includes("Restore this version"), "unsupported restore is not offered");
  await React.act(() => renderWithNavigation(React.createElement(Context, { ...props, hosted: false })));
  assert(host.textContent?.includes("master"), "native history retains the daemon's author label");
  hostedHistory = true;
  await go("/projects/cadence/context?file=README.md");
  await React.act(async () => {
    renderWithNavigation(React.createElement(Context, { ...props, hosted: true, viewerSub: "usr_viewer_fixture" }));
    await flush();
  });
  await go("/projects/cadence/context?file=README.md&mode=history");
  const hostedHistoryText = host.textContent ?? "";
  assert(
    hostedHistoryText.includes("you · current") && hostedHistoryText.includes("a contributor") &&
    !hostedHistoryText.includes("usr_viewer_fixture") && !hostedHistoryText.includes("teammatefixture123"),
    "hosted history identifies the viewer and a teammate without exposing subject ids",
  );
  hostedHistory = false;
  await render();
  await go("/projects/cadence/context?file=logo.png");
  await render({ project: "assets" });
  sessionStorage.setItem("cadence.sessionKey", "synthetic-unit-tab-key");
  await go("/projects/assets/context?file=logo.png");
  await React.act(flush);
  const image = host.querySelector("img");
  const expectedPng = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aYkAAAAASUVORK5CYII=";
  assert(image?.getAttribute("src") === expectedPng, "pasted blob uses image metadata and renders the actual PNG bytes as a data URL");
  assert(imageFetchRequests.some(({ path, headers }) => path === "projects/assets/logo.png" && new Headers(headers).get("X-Cadence-Session") === "synthetic-unit-tab-key"), "unit mock confirms the project-scoped image fetch includes this synthetic tab key (not native-auth proof)");
  await render({ project: "other" });
  assert(!host.textContent?.includes("Draft in this project"), "changing project clears prior editor state");
  const beforeInvalid = requests.length;
  await go("/projects/other/context?file=..%2Fprivate.md");
  assert(host.textContent?.includes("outside the project") && requests.length === beforeInvalid, "invalid path is refused before any request");
  unavailable = true;
  await go("/projects/other/context");
  assert(host.textContent?.includes("Sign in to view these pages"), "unsigned access has a clear sign-in state");
  unavailable = false;
  missing = true;
  await render({ project: "empty", readOnly: true });
  assert(host.textContent?.includes("No project context yet"), "missing project root has an empty state");
  assert(Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Create project context")?.disabled, "empty read-only context cannot create folders");
  assert(writes.length === 2, "mounting and reading never writes to initialize a root");
  missing = false;
  await wiki.mv(pagePath, "projects/cadence/brief.md");
  assert(writes[2]?.from === pagePath && writes[2]?.to === "projects/cadence/brief.md", "move sends the actual HTTP contract");
  conflict = true;
  try { await wiki.save(pagePath, "changed", "base"); throw new Error("conflict wrongly resolved"); } catch (error) { assert(error instanceof WikiError && error.status === 409, "successful conflict envelopes reject the save promise"); }
  conflict = false;
  await go("/projects/cadence/context?file=README.md&mode=edit");
  stashDraft(sessionStorage, { path: pagePath, text: "Pending navigation draft", baseRev: "base-rev", at: 2 });
  await render();
  const pendingSave = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Save");
  assert(pendingSave && !pendingSave.disabled, "pending-navigation draft can be saved");
  holdSave = true;
  await React.act(async () => { pendingSave.click(); await flush(); });
  await go("/projects/cadence/context?mode=search&q=kept");
  stashDraft(sessionStorage, { path: pagePath, text: "Newer draft in another editor", baseRev: "base-rev", at: 3 });
  await React.act(async () => { finishSave?.(); await flush(); });
  holdSave = false;
  assert(location.search.includes("mode=search") && location.search.includes("q=kept"), "a completed save does not pull the operator away from a newer destination");
  assert(sessionStorage.getItem(draftKey(pagePath))?.includes("Newer draft in another editor"), "a late save does not erase a newer draft for the same page");
  await React.act(async () => {
    renderWithNavigation(React.createElement(Wiki, { route: { screen: "wiki", mode: "browse", path: pagePath, query: null }, navHref: (route) => route.screen === "wiki" ? `/wiki/${route.mode}/${route.path ?? ""}` : "/", readOnly: true, actor: "master", onToast: () => {} }));
    await flush();
  });
  await React.act(flush);
  assert(host.querySelectorAll(".wk-document-header").length === 1 && host.querySelectorAll("h1").length === 1, "global Wiki uses the same single-header reader");
  assert(Array.from(host.querySelectorAll("button")).some((button) => button.textContent?.trim() === "Files"), "global Wiki uses the same collapsible explorer");
  assert(Array.from(host.querySelectorAll<HTMLButtonElement>(".wk-document-more button")).find((button) => button.textContent === "Edit")?.disabled, "read-only Wiki keeps Edit disabled in More");

  // The pane now drives the durable transfer import; the queue contract
  // below is unchanged, so it is asserted at that seam.
  const transferModule = require("../src/features/wiki/transfer");
  const originalImport = transferModule.importFile;
  const uploads: string[] = [];
  transferModule.importFile = async (_dir: string, file: File) => { uploads.push(file.name); return { outcome: "applied", extraction: "indexed", index: "covered" }; };
  await React.act(async () => {
    renderWithNavigation(React.createElement(UploadPane, { dir: "projects/cadence", navHref: () => "/", readOnly: true, onToast: () => {}, onUploaded: () => {} }));
    await flush();
  });
  await React.act(async () => {
    const drop = new win.Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { files: [new win.File(["notes"], "notes.md")] } });
    host.querySelector(".wk-dropwrap")?.dispatchEvent(drop);
    await flush();
  });
  assert(uploads.length === 0 && !host.querySelector(".wk-uprow"), "a read-only file drop neither queues nor starts an upload");
  const uploadProps = { dir: "projects/cadence", navHref: () => "/", readOnly: false, onToast: () => {}, onUploaded: () => {} };
  let releaseUpload: (() => void) | null = null;
  transferModule.importFile = async (_dir: string, file: File) => {
    uploads.push(file.name);
    if (uploads.length === 1) await new Promise<void>((resolve) => { releaseUpload = resolve; });
    return { outcome: "applied", extraction: "indexed", index: "covered" };
  };
  await React.act(() => renderWithNavigation(React.createElement(UploadPane, uploadProps)));
  const choose = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Choose files");
  const picker = host.querySelector("input[type='file']");
  assert(choose && picker, "upload has a native Choose files button");
  let pickerOpened = false;
  picker.addEventListener("click", () => { pickerOpened = true; });
  await React.act(() => choose.click());
  assert(pickerOpened, "Choose files opens the native picker");
  await React.act(async () => {
    Object.defineProperty(picker, "files", { configurable: true, value: [new win.File(["one"], "one.md"), new win.File(["two"], "two.md")] });
    picker.dispatchEvent(new win.Event("change", { bubbles: true }));
    await flush();
  });
  const clearUploads = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Clear completed uploads");
  assert(Number(uploads.length) === 1 && clearUploads?.disabled, "uploads are sequential and an active queue cannot be cleared");
  await React.act(() => renderWithNavigation(React.createElement(UploadPane, { ...uploadProps, readOnly: true })));
  await React.act(async () => { releaseUpload?.(); await flush(); });
  assert(Number(uploads.length) === 1, "becoming read-only pauses remaining queued uploads");
  await React.act(async () => { renderWithNavigation(React.createElement(UploadPane, uploadProps)); await flush(); });
  await React.act(flush);
  assert(uploads.join(",") === "one.md,two.md" && host.querySelectorAll(".wk-uprow.done").length === 2 && !clearUploads.disabled, "the queue resumes without losing either completed row");
  await React.act(() => clearUploads.click());
  assert(!host.querySelector(".wk-uprow"), "completed uploads can be cleared");
  transferModule.importFile = originalImport;

  const folderErrors: string[] = [];
  const folderProps = { receipt: null, onReceipt: () => {}, entries: [{ name: "README.md", path: pagePath, kind: "page" as const }], navHref: () => "/", readOnly: false, onRefresh: () => {}, onToast: () => {}, onFail: (error: unknown) => folderErrors.push(String(error)) };
  const renderFolder = async (readOnly = false) => {
    await React.act(() => renderWithNavigation(React.createElement(WikiScopeContext, { value: { root: "projects/cadence", label: "Cadence" } }, React.createElement(FolderPane, { ...folderProps, readOnly }))));
  };
  await renderFolder();
  assert(host.querySelector(".wk-flist") && host.querySelector("[aria-label='List view']")?.getAttribute("aria-pressed") === "true", "folder defaults to a compact list");
  const actions = host.querySelector<HTMLButtonElement>("[aria-label='README.md actions']");
  assert(actions, "each file has an action button");
  await React.act(() => actions.click());
  assert(actions.getAttribute("aria-expanded") === "true" && host.querySelector(".wk-fmenu"), "file actions announce their expanded state");
  await React.act(() => window.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  assert(!host.querySelector(".wk-fmenu") && document.activeElement === actions, "Escape closes file actions and returns focus to the trigger");
  await React.act(() => actions.click());
  const rename = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Rename");
  assert(rename, "Rename is offered for a page");
  await React.act(() => rename.click());
  const name = host.querySelector<HTMLInputElement>("input[name='name']");
  assert(name && host.querySelector("label")?.htmlFor === name.id && host.textContent?.includes("Rename README.md"), "Rename identifies the file and labels its input");
  const beforeRename = writes.length;
  await React.act(() => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set?.call(name, "brief.md");
    name.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  await React.act(async () => { host.querySelector("form")?.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true })); await flush(); });
  assert(writes[beforeRename]?.from === pagePath && writes[beforeRename]?.to === "projects/cadence/brief.md", "submitting Rename keeps the page in its folder");
  await React.act(() => actions.click());
  const move = Array.from(host.querySelectorAll("button")).find((button) => button.textContent === "Move");
  assert(move, "Move is offered for a page");
  await React.act(() => move.click());
  const destination = host.querySelector<HTMLInputElement>("input[name='destination']");
  assert(destination && destination.getAttribute("aria-describedby") && host.querySelector("label")?.htmlFor === destination.id, "Move labels and explains the destination path");
  const beforeMove = writes.length;
  await React.act(() => {
    Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")?.set?.call(destination, "projects/other/private.md");
    destination.dispatchEvent(new win.Event("input", { bubbles: true }));
  });
  await React.act(async () => { host.querySelector("form")?.dispatchEvent(new win.Event("submit", { bubbles: true, cancelable: true })); await flush(); });
  assert(writes.length === beforeMove && folderErrors.some((error) => error.includes("inside this project")), "Move cannot leave the selected project's context");
  await renderFolder(true);
  assert(host.querySelector<HTMLButtonElement>("button[type='submit']")?.disabled && destination.disabled, "an open file form becomes disabled when the board is read-only");

  const renderWikiFolder = async (path: string, managedFiles = true) => {
    await React.act(async () => renderWithNavigation(React.createElement(Wiki, {
      route: { screen: "wiki", mode: "browse", path, query: null },
      managedFiles, readOnly: false, actor: "master", onToast: () => {}, navHref: () => "/wiki",
    })));
  };
  const settleManaged = async (path: string, response: Response) => {
    const resolve = pendingManaged.get(path);
    assert(resolve, `Workspace files were requested for ${path}`);
    pendingManaged.delete(path);
    await React.act(async () => resolve(response));
  };
  const folderIsEmpty = () => host.textContent?.includes("This folder is empty");
  const hasPendingStatus = () => Array.from(host.querySelectorAll("[role='status']"))
    .some((status) => status.textContent === "Loading workspace files…" && !status.classList.contains("sr-only"));
  const paintStatus = () => React.act(async () => {
    await new Promise<void>((resolve) => window.requestAnimationFrame(() => window.requestAnimationFrame(() => resolve())));
  });

  await renderWikiFolder("projects");
  await paintStatus();
  const readyLink = host.querySelector<HTMLAnchorElement>(".wk-pane .wk-frow a");
  assert(readyLink && hasPendingStatus() && !host.querySelector(".wk-pane h2"), "ready folder links remain usable beside a quiet status, not a placeholder Workspace files card");
  readyLink.focus();
  await settleManaged("projects", json({ files: [] }));
  assert(document.activeElement === readyLink && !hasPendingStatus() && !folderIsEmpty(), "empty workspace results do not remount the active folder row or claim the folder is empty");

  const workspaceStatus = ".wk-pane [role='status'][aria-atomic='true']";
  await renderWikiFolder("projects", false);
  assert(!host.querySelector(workspaceStatus) && document.activeElement === readyLink, "turning managed files off removes only their status and keeps the focused row");
  const scheduleFrame = window.requestAnimationFrame;
  const cancelFrame = window.cancelAnimationFrame;
  // Hold rendering at the mount boundary before advancing the actual status callback.
  let nextFrame = 0;
  const frames = new Map<number, FrameRequestCallback>();
  window.requestAnimationFrame = (callback) => {
    frames.set(++nextFrame, callback);
    return nextFrame;
  };
  window.cancelAnimationFrame = (id) => { frames.delete(id); };
  const paint = () => {
    for (const [id, callback] of Array.from(frames)) if (frames.delete(id)) callback(0);
  };
  try {
    await renderWikiFolder("projects");
    const liveRegion = host.querySelector(workspaceStatus);
    assert(liveRegion && liveRegion.textContent?.trim() === "", "re-enabling workspace files first mounts an empty live region");
    await React.act(() => { paint(); paint(); });
    assert(host.querySelector(workspaceStatus) === liveRegion && hasPendingStatus() && document.activeElement === readyLink, "the same live region receives the loading text without replacing the focused row");
    await settleManaged("projects", json({ files: [] }));
    assert(liveRegion.textContent?.trim() === "", "the live region clears when the lookup settles");
  } finally {
    window.requestAnimationFrame = scheduleFrame;
    window.cancelAnimationFrame = cancelFrame;
  }

  await renderWikiFolder("projects/no-files");
  await paintStatus();
  assert(hasPendingStatus() && !folderIsEmpty(), "a folder with no classic entries is not yet known empty");
  await settleManaged("projects/no-files", json({ files: [] }));
  assert(folderIsEmpty() && !hasPendingStatus(), "two successful empty reads render the folder empty state");

  await renderWikiFolder("projects/managed-only");
  await settleManaged("projects/managed-only", json({ files: [{
    file: { id: "fixture-managed", version: 2, title: "Managed project document" },
    actions: { approve: false, archive: false, restore: false },
  }] }));
  assert(Array.from(host.querySelectorAll(".wk-pane a")).some((link) => link.textContent === "Managed project document · v2") && !folderIsEmpty(), "managed-only content is reachable without a contradictory empty message");

  await renderWikiFolder("projects/unavailable");
  await settleManaged("projects/unavailable", json({ error: "Workspace files unavailable" }, 503));
  assert(host.querySelector(".wk-pane [role='alert']")?.textContent === "Workspace files unavailable" && !folderIsEmpty() && !hasPendingStatus(), "a failed read reports its error without claiming the folder is empty");

  await renderWikiFolder("projects/classic-only", false);
  assert(folderIsEmpty() && !pendingManaged.has("projects/classic-only"), "classic-only folders are empty without waiting for or requesting workspace files");
  await React.act(() => view.unmount());
  console.log("project Wiki interaction checks passed");
}
run().catch((error) => { console.error(error); throw error; });
export {};
