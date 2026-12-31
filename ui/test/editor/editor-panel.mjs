// Integration test for the editor panel and EditorSurface contract
// (src/editor/editor-panel.ts, editor-surface.ts, and the file
// read/write half of src/workspace/workspace-api.ts). Bundles the modules with esbuild
// and drives them in jsdom.
//
// jsdom note: CodeMirror 6 runs in jsdom once Range gains the measurement
// shims below (getBoundingClientRect / getClientRects), so the surface
// contract - open, dirty tracking, markSaved - is tested against the real
// CodeMirrorSurface. The panel logic (dirty title, save flow, conflict
// dialog) is tested with the real EditorPanel and a stubbed surface, so
// those assertions never depend on editor internals.
//
// Run: node --test test/editor/editor-panel.mjs
import { writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as esbuild from "esbuild";
import { JSDOM } from "jsdom";

const uiDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

const bundle = await esbuild.build({
  stdin: {
    contents: `
      export { EditorPanel } from "./src/editor/editor-panel.ts";
      export { CodeMirrorSurface } from "./src/editor/editor-surface.ts";
      export { PanelTab } from "./src/layout/panel-tab.ts";
    `,
    resolveDir: path.join(uiDir, ".."),
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
  // The modules under test import their colocated CSS; strip it - the
  // test drives only the JS, and jsdom applies no stylesheets anyway.
  loader: { ".css": "empty" },
});

const dom = new JSDOM("<!doctype html><html><body></body></html>", {
  url: "http://127.0.0.1:7910/",
  pretendToBeVisual: true,
});
const { window } = dom;

// CodeMirror measures text through Range, which jsdom does not layout;
// zero-rect shims are enough because the test never asserts geometry.
const zeroRect = () => ({
  x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0,
  toJSON: () => ({}),
});
window.Range.prototype.getBoundingClientRect = zeroRect;
window.Range.prototype.getClientRects = () => ({
  length: 0,
  item: () => null,
  [Symbol.iterator]: [][Symbol.iterator],
});
window.HTMLElement.prototype.getClientRects = function getClientRects() {
  return { length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] };
};
if (!window.HTMLElement.prototype.getBoundingClientRect) {
  window.HTMLElement.prototype.getBoundingClientRect = zeroRect;
}
window.Element.prototype.scrollTo = () => {};
window.HTMLElement.prototype.scrollIntoView = () => {};

for (const key of [
  "document",
  "navigator",
  "Window",
  "HTMLElement",
  "Node",
  "Element",
  "Range",
  "Event",
  "CustomEvent",
  "MutationObserver",
  "getComputedStyle",
  "requestAnimationFrame",
  "cancelAnimationFrame",
]) {
  if (!(key in globalThis) && key in window) {
    globalThis[key] = window[key];
  }
}
globalThis.window = window;
globalThis.document = window.document;

const bundlePath = path.join(os.tmpdir(), "runvil-editor-panel-test.mjs");
await writeFile(bundlePath, bundle.outputFiles[0].text);
const { EditorPanel, CodeMirrorSurface, PanelTab } = await import(pathToFileURL(bundlePath).href);

const failures = [];
function check(name, condition) {
  if (!condition) failures.push(name);
}

async function flush() {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

// --- A scripted workspace file API with a token state machine -------------
//
// The "disk" holds text and an opaque conflict token (a counter rendered
// as a string, as the server's token is opaque to the client). PUT with a
// matching expected token writes and bumps the token; a stale token
// answers 409 with the server's modified_conflict code. `failNextPut`
// forces one conflict regardless, so the test can arm the race
// deterministically.
const FILE_PATH = "C:\\project\\a.txt";
const disk = { text: "hello\n", tokenSeq: 100, failNextPut: false };
const diskToken = () => `t${disk.tokenSeq}`;
const puts = [];
globalThis.fetch = async (url, options) => {
  const target = typeof url === "string" ? url : url.url;
  if (target.startsWith("/workspace/file") && !options) {
    return {
      ok: true,
      status: 200,
      json: async () => ({
        path: FILE_PATH,
        size: disk.text.length,
        token: diskToken(),
        text: disk.text,
      }),
    };
  }
  if (target === "/workspace/file" && options?.method === "PUT") {
    const body = JSON.parse(options.body);
    puts.push(body);
    if (disk.failNextPut || body.expected_token !== diskToken()) {
      disk.failNextPut = false;
      return {
        ok: false,
        status: 409,
        json: async () => ({
          error: { message: "file changed on disk since it was read", code: "modified_conflict" },
        }),
      };
    }
    disk.text = body.text;
    disk.tokenSeq += 100;
    return {
      ok: true,
      status: 200,
      json: async () => ({
        path: FILE_PATH,
        size: disk.text.length,
        token: diskToken(),
        text: disk.text,
      }),
    };
  }
  throw new Error(`unexpected fetch in the ws-editor-panel test: ${target}`);
};

// --- A stub EditorSurface: the panel's contract, no editor internals ------
function createStubSurface() {
  const listeners = new Set();
  return {
    element: window.document.createElement("div"),
    opened: [],
    currentText: "",
    dirty: false,
    open(document) {
      this.opened.push(document);
      this.currentText = document.text;
      this.setDirty(false);
    },
    text() {
      return this.currentText;
    },
    markSaved(text) {
      this.setDirty(this.currentText !== text);
    },
    isDirty() {
      return this.dirty;
    },
    setReadOnly() {},
    onDirtyChange(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    focus() {},
    dispose() {},
    setDirty(dirty) {
      if (dirty === this.dirty) return;
      this.dirty = dirty;
      for (const listener of listeners) listener(dirty);
    },
    type(text) {
      this.currentText = text;
      this.setDirty(true);
    },
  };
}

function fakeParameters(path, id = `editor:${path}`) {
  const titles = [];
  return {
    params: { path },
    api: { id, setTitle: (title) => titles.push(title) },
    titles,
  };
}

/** The header tab Dockview would mount for a panel id, wired the way the dock wires it. */
function mountTab(id, title) {
  const tab = new PanelTab();
  tab.init({
    api: { id, component: "editor", onDidTitleChange: () => ({ dispose() {} }) },
    title,
    tabLocation: "header",
    params: {},
    containerApi: {},
    group: {},
  });
  return tab;
}

// --- Panel logic: open, dirty title, save, conflict dialog -----------------

const stub = createStubSurface();
const params = fakeParameters(FILE_PATH, "editor-a");
// The tab mounts before the panel, as Dockview mounts a panel's tab with it.
const panelTab = mountTab("editor-a", "a.txt");
const panel = new EditorPanel({ createSurface: () => stub });
panel.init(params);
await flush();
const dotted = () => panelTab.element.classList.contains("ws-tab--dirty");

check(
  "opening a file loads its text into the surface",
  stub.opened.length === 1 && stub.opened[0].text === "hello\n",
);
check("the tab title is the file's base name", params.titles.at(-1) === "a.txt");
check("a freshly opened document is not dirty", !panel.isDirty());
check("a clean document's tab shows no dirty dot", !dotted());

stub.type("hello world\n");
check("typing sets the dirty state", panel.isDirty());
check("dirty state shows as the tab's dot", dotted());
check("the dirty title carries no bullet prefix", params.titles.every((title) => !title.includes("●")));
check("the dirty title is still the file's base name", params.titles.at(-1) === "a.txt");

await panel.save();
check("save writes with the read token", puts.length === 1 && puts[0].expected_token === "t100");
check("save sends the editor text", puts[0].text === "hello world\n");
check("save clears the dirty state", !panel.isDirty());
check("save clears the tab's dirty dot", !dotted());
check("save leaves the clean title", params.titles.at(-1) === "a.txt");

// A tab that mounts after the panel went dirty still shows the dot.
stub.type("typed before the tab mounted\n");
panelTab.dispose();
const lateTab = mountTab("editor-a", "a.txt");
check("a tab mounted while the panel is dirty shows the dot at once", lateTab.element.classList.contains("ws-tab--dirty"));
stub.markSaved(stub.text());
check("a clean panel's dot goes out", !lateTab.element.classList.contains("ws-tab--dirty"));
lateTab.dispose();
// Back to the saved text, so the conflict cases below start from the disk's content.
stub.currentText = "hello world\n";

// Stale token: the next PUT conflicts, surfacing the dialog.
stub.type("local edits\n");
disk.failNextPut = true;
await panel.save();
const overlay = panel.element.querySelector(".ws-editor-conflict-overlay");
check("a stale modified-time token surfaces the conflict dialog", !!overlay);
check(
  "the conflict dialog is a modal dialog",
  overlay?.querySelector(".ws-editor-conflict")?.getAttribute("role") === "dialog" &&
    overlay.querySelector(".ws-editor-conflict")?.getAttribute("aria-modal") === "true",
);
check(
  "the conflict dialog wears Cursor's confirmation skin",
  overlay?.classList.contains("modal-overlay--confirmation") === true &&
    overlay.querySelector(".ws-editor-conflict")?.classList.contains("modal-dialog--confirmation") === true,
);
check("the conflicted save did not write", disk.text === "hello world\n");

// Escape dismisses without resolving the conflict.
document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape" }));
check("Escape dismisses the conflict dialog", !panel.element.querySelector(".ws-editor-conflict-overlay"));
check("dismissing leaves the editor dirty", panel.isDirty());

// Reload: the on-disk text replaces the editor's text.
disk.text = "on disk\n";
disk.failNextPut = true;
await panel.save();
const reloadButton = [...panel.element.querySelectorAll(".ws-editor-conflict__button")].find(
  (button) => button.textContent === "Reload",
);
reloadButton.click();
await flush();
check("Reload dismisses the dialog", !panel.element.querySelector(".ws-editor-conflict-overlay"));
check(
  "Reload replaces the editor text with the on-disk text",
  stub.opened.at(-1).text === "on disk\n",
);
check("Reload clears the dirty state", !panel.isDirty());

// Overwrite: re-read the fresh token, then write the editor's text.
stub.type("mine\n");
disk.failNextPut = true;
await panel.save();
const overwriteButton = [...panel.element.querySelectorAll(".ws-editor-conflict__button")].find(
  (button) => button.textContent === "Overwrite",
);
const putsBeforeOverwrite = puts.length;
overwriteButton.click();
await flush();
check("Overwrite dismisses the dialog", !panel.element.querySelector(".ws-editor-conflict-overlay"));
check(
  "Overwrite re-reads the token and writes the editor text",
  puts.length === putsBeforeOverwrite + 1 &&
    puts.at(-1).text === "mine\n" &&
    puts.at(-1).expected_token === `t${disk.tokenSeq - 100}`,
);
check("Overwrite wins the file", disk.text === "mine\n");
check("Overwrite clears the dirty state", !panel.isDirty());

// The conflict dialog traps Tab inside its buttons (jsdom only tracks
// focus for connected elements, so the panel mounts for this pass).
stub.type("trap check\n");
disk.failNextPut = true;
await panel.save();
window.document.body.appendChild(panel.element);
const trapButtons = [...panel.element.querySelectorAll(".ws-editor-conflict__button")];
trapButtons.at(-1).focus();
document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Tab" }));
check("Tab wraps focus from the last button to the first", document.activeElement === trapButtons[0]);
trapButtons[0].focus();
document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Tab", shiftKey: true }));
check(
  "Shift+Tab wraps focus from the first button to the last",
  document.activeElement === trapButtons.at(-1),
);
document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape" }));
panel.element.remove();

// Revert File on a dirty editor asks first, in the same confirmation skin.
panel.requestRevert();
const revertOverlay = panel.element.querySelector(".ws-editor-revert-overlay");
check(
  "Revert File on a dirty editor opens the confirmation prompt",
  revertOverlay?.classList.contains("modal-overlay--confirmation") === true &&
    revertOverlay.querySelector(".ws-editor-revert")?.classList.contains("modal-dialog--confirmation") === true,
);
document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape" }));
check("Escape dismisses the revert prompt", !panel.element.querySelector(".ws-editor-revert-overlay"));

// --- The real CodeMirrorSurface honors the EditorSurface contract ---------

const surface = new CodeMirrorSurface();
window.document.body.appendChild(surface.element);
surface.open({ path: FILE_PATH, text: "one\n" });
check("the real surface mounts a CodeMirror editor", !!surface.element.querySelector(".cm-editor"));
check("the real surface starts clean", !surface.isDirty());
check("the real surface reports its text", surface.text() === "one\n");

// Type through the view's dispatch, as user input would. The view is
// TypeScript-private but reachable at runtime, which keeps the dirty
// assertions on the real updateListener instead of a reimplementation.
const view = surface.element.querySelector(".cm-content");
check("the editor content is editable", view?.getAttribute("contenteditable") === "true");

const dirtyEvents = [];
const unsubscribe = surface.onDirtyChange((dirty) => dirtyEvents.push(dirty));
surface.view.dispatch({ changes: { from: 3, insert: "!" } });
check("an edit sets the real surface dirty", surface.isDirty());
check("the dirty transition fires the listener", dirtyEvents.join(",") === "true");
check("the edit landed in the document", surface.text() === "one!\n");

// Reverting the edit by hand returns to the saved baseline: clean again.
surface.view.dispatch({ changes: { from: 3, to: 4 } });
check("reverting to the saved text clears dirty", !surface.isDirty());
check("the clean transition fires the listener", dirtyEvents.join(",") === "true,false");

surface.view.dispatch({ changes: { from: 0, insert: "x" } });
check("a second edit dirties again", surface.isDirty());
surface.markSaved(surface.text());
check("markSaved with the current text clears dirty and rebaselines", !surface.isDirty());
surface.view.dispatch({ changes: { from: 1, to: 1 } });
check("a no-op change keeps the surface clean", !surface.isDirty());

surface.open({ path: FILE_PATH, text: "two\n" });
check("reopening replaces the document", surface.text() === "two\n" && !surface.isDirty());
unsubscribe();
surface.dispose();
check("dispose tears the editor down", !surface.element.querySelector(".cm-editor"));

// --- Line navigation (`line` param, `pendingLine`, and reload races) ------
{
  const MULTI_LINE = "line 1\nline 2\nline 3\nline 4\nline 5\n";
  const lineStart = (doc, n) => doc.line(n).from;
  const deferred = () => {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  };

  // 1. Initial open with `line` defers until `load()` resolves, and an
  //    `update()` arriving while the initial load is still in flight
  //    supersedes that pending line.
  const firstRead = deferred();
  const navSurface = new CodeMirrorSurface();
  window.document.body.appendChild(navSurface.element);
  const navPanel = new EditorPanel({
    createSurface: () => navSurface,
    readFile: () => firstRead.promise,
  });
  const navParams = fakeParameters(FILE_PATH, "editor-nav-1");
  navParams.params.line = 2;
  navPanel.init(navParams);
  navPanel.update({ params: { path: FILE_PATH, line: 4 } });
  check(
    "update during initial load does not jump before the document opens",
    navPanel.editorView() === null,
  );
  firstRead.resolve({ path: FILE_PATH, size: MULTI_LINE.length, token: "t1", text: MULTI_LINE });
  await flush();
  const navView = navPanel.editorView();
  check(
    "completing initial load jumps to the latest pending line",
    navView !== null && navView.state.selection.main.head === lineStart(navView.state.doc, 4),
  );

  // 2. Immediate `update()` on a loaded editor moves the cursor at once,
  //    clamping out-of-range lines and ignoring non-positive / non-integer values.
  navPanel.update({ params: { path: FILE_PATH, line: 2 } });
  check(
    "update on a loaded editor jumps immediately to the requested line",
    navView.state.selection.main.head === lineStart(navView.state.doc, 2),
  );
  navPanel.update({ params: { path: FILE_PATH, line: 999 } });
  check(
    "update clamps lines past the end of the document to the last line",
    navView.state.selection.main.head === lineStart(navView.state.doc, navView.state.doc.lines),
  );
  for (const invalid of [0, -3, 1.5, "3", undefined]) {
    const before = navView.state.selection.main.head;
    navPanel.update({ params: { path: FILE_PATH, line: invalid } });
    check(
      `update ignores invalid line value ${String(invalid)}`,
      navView.state.selection.main.head === before,
    );
  }
  navPanel.dispose();
  navSurface.element.remove();

  // 3. Reload race (`loading = true` on a loaded panel): an `update()` during
  //    a reload defers instead of jumping on the outgoing document, and if the
  //    reload fails, a subsequent immediate `update()` clears the stale
  //    `pendingLine` so a later reload does not jump back to it.
  let readCall = 0;
  let failingReload;
  let recoveryReload;
  const raceSurface = new CodeMirrorSurface();
  window.document.body.appendChild(raceSurface.element);
  const racePanel = new EditorPanel({
    createSurface: () => raceSurface,
    readFile: () => {
      readCall += 1;
      if (readCall === 1) {
        return Promise.resolve({ path: FILE_PATH, size: MULTI_LINE.length, token: "t1", text: MULTI_LINE });
      }
      if (readCall === 2) {
        failingReload = deferred();
        return failingReload.promise;
      }
      recoveryReload = deferred();
      return recoveryReload.promise;
    },
  });
  racePanel.init(fakeParameters(FILE_PATH, "editor-nav-2"));
  await flush();
  const raceView = racePanel.editorView();
  racePanel.update({ params: { path: FILE_PATH, line: 1 } });

  // Clean revert starts a reload while `loaded` is already true.
  racePanel.requestRevert();
  racePanel.update({ params: { path: FILE_PATH, line: 5 } });
  check(
    "update during an in-flight reload defers instead of jumping on the outgoing document",
    raceView.state.selection.main.head === lineStart(raceView.state.doc, 1),
  );
  failingReload.reject(new Error("transient read failure"));
  await flush();
  check(
    "a failed reload leaves the outgoing cursor position intact",
    raceView.state.selection.main.head === lineStart(raceView.state.doc, 1),
  );

  // Immediate navigation after the failed reload must clear the stale pendingLine (5).
  racePanel.update({ params: { path: FILE_PATH, line: 3 } });
  check(
    "immediate update after a failed reload jumps to the newer line",
    raceView.state.selection.main.head === lineStart(raceView.state.doc, 3),
  );

  // A subsequent reload with no new line request must not replay the stale line 5.
  racePanel.requestRevert();
  recoveryReload.resolve({ path: FILE_PATH, size: MULTI_LINE.length, token: "t2", text: MULTI_LINE });
  await flush();
  const recoveredView = racePanel.editorView();
  check(
    "a later reload does not replay a stale pendingLine cleared by immediate update",
    recoveredView.state.selection.main.head === lineStart(recoveredView.state.doc, 1),
  );

  // A successful reload consumes a line requested while the reload was in flight.
  let finalReload;
  const okSurface = new CodeMirrorSurface();
  window.document.body.appendChild(okSurface.element);
  let okCalls = 0;
  const okPanel = new EditorPanel({
    createSurface: () => okSurface,
    readFile: () => {
      okCalls += 1;
      if (okCalls === 1) {
        return Promise.resolve({ path: FILE_PATH, size: MULTI_LINE.length, token: "t1", text: MULTI_LINE });
      }
      finalReload = deferred();
      return finalReload.promise;
    },
  });
  okPanel.init(fakeParameters(FILE_PATH, "editor-nav-3"));
  await flush();
  okPanel.requestRevert();
  okPanel.update({ params: { path: FILE_PATH, line: 4 } });
  finalReload.resolve({ path: FILE_PATH, size: MULTI_LINE.length, token: "t2", text: MULTI_LINE });
  await flush();
  const okView = okPanel.editorView();
  check(
    "completing an in-flight reload jumps to the line requested during reload",
    okView.state.selection.main.head === lineStart(okView.state.doc, 4),
  );

  racePanel.dispose();
  raceSurface.element.remove();
  okPanel.dispose();
  okSurface.element.remove();
}

if (failures.length > 0) {
  console.error(`ws-editor-panel: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("ws-editor-panel: all assertions passed");
process.exit(0);
