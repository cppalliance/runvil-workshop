// Pure Node unit test for `src/shell/native-dialogs.ts`: capability checks
// (`hasDesktopRuntime`), options forwarding for file/folder/save pickers,
// desktop quit, event emission, OS file-drop bridges, cancel handling, and
// refusal swallowing without `jsdom`.
// Run: node --test ui/app/unit/shell/native-dialogs.mjs
import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import * as esbuild from "esbuild";

const appDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const helpersDir = path.join(appDir, "test", "helpers");

const tauriCoreStubPlugin = {
  name: "tauri-core-stub",
  setup(build) {
    build.onResolve({ filter: /^@tauri-apps\/api\/core$/ }, () => ({
      path: "tauri-core-stub",
      namespace: "stub",
    }));
    build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
      contents: `
        export function invoke(cmd) {
          const state = (window.__TAURI_CORE__ ??= { calls: [], fail: false });
          if (state.fail) {
            return Promise.reject(new Error("invoke refused"));
          }
          state.calls.push(cmd);
          return Promise.resolve();
        }
      `,
      loader: "js",
    }));
  },
};

const bundle = await esbuild.build({
  stdin: {
    contents: `
      export {
        hasDesktopRuntime,
        pickFile,
        pickDirectory,
        pickSavePath,
        emitDesktopEvent,
        quitDesktop,
        postDesktopDroppedFiles,
        onDesktopFileDrop,
      } from "./src/shell/native-dialogs.ts";
    `,
    resolveDir: appDir,
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
  plugins: [tauriCoreStubPlugin],
  alias: {
    "@tauri-apps/plugin-dialog": path.join(helpersDir, "tauri-dialog-stub.mjs"),
    "@tauri-apps/api/event": path.join(helpersDir, "tauri-event-stub.mjs"),
  },
});

const {
  hasDesktopRuntime,
  pickFile,
  pickDirectory,
  pickSavePath,
  emitDesktopEvent,
  quitDesktop,
  postDesktopDroppedFiles,
  onDesktopFileDrop,
} = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString("base64")}`
);

test("without desktop runtime every native dialog, quit, event, and drop call is a safe no-op", async () => {
  const prevWindow = globalThis.window;
  const posted = [];
  let listeners = 0;
  globalThis.window = {
    chrome: {
      webview: {
        postMessageWithAdditionalObjects: (msg, files) => posted.push({ msg, files }),
      },
    },
    addEventListener: () => {
      listeners += 1;
    },
  };
  try {
    assert.equal(hasDesktopRuntime(), false);
    assert.equal(await pickFile({ title: "Open File" }), null);
    assert.equal(await pickDirectory("Add Folder"), null);
    assert.equal(await pickSavePath({ title: "Save As", defaultPath: "a.txt" }), null);
    await emitDesktopEvent("runvil:workspace-opened", { path: "C:\\a.rvwork" });
    await quitDesktop();
    postDesktopDroppedFiles({ length: 1, 0: { name: "a.md" } });
    const sub = onDesktopFileDrop(() => {});
    sub.dispose();
    assert.equal(posted.length, 0);
    assert.equal(listeners, 0);
    assert.equal(globalThis.window.__TAURI_DIALOG__, undefined);
    assert.equal(globalThis.window.__TAURI_EVENTS__, undefined);
    assert.equal(globalThis.window.__TAURI_CORE__, undefined);
  } finally {
    globalThis.window = prevWindow;
  }
});

test("with desktop runtime pickers, quit, events, and drop bridges forward options and swallow refusal", async () => {
  const prevWindow = globalThis.window;
  const warnings = [];
  const realWarn = console.warn;
  console.warn = (...args) => warnings.push(args.join(" "));
  const target = new EventTarget();
  const posted = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {},
    __TAURI_DIALOG__: { calls: [], answer: "C:\\work\\a.md" },
    __TAURI_EVENTS__: { emitted: [], fail: false },
    __TAURI_CORE__: { calls: [], fail: false },
    chrome: {
      webview: {
        postMessageWithAdditionalObjects: (message, objects) => posted.push({ message, objects }),
      },
    },
    addEventListener: target.addEventListener.bind(target),
    removeEventListener: target.removeEventListener.bind(target),
  };
  try {
    assert.equal(hasDesktopRuntime(), true);
    const file = await pickFile({
      title: "Choose Prompt",
      filters: [{ name: "Prompt", extensions: ["md"] }],
    });
    assert.equal(file, "C:\\work\\a.md");
    assert.equal(globalThis.window.__TAURI_DIALOG__.calls.at(-1).directory, false);

    globalThis.window.__TAURI_DIALOG__.answer = null;
    assert.equal(await pickDirectory("Add Folder"), null);
    assert.equal(globalThis.window.__TAURI_DIALOG__.calls.at(-1).directory, true);

    globalThis.window.__TAURI_DIALOG__.answer = "C:\\work\\Alpha.rvwork";
    assert.equal(
      await pickSavePath({ title: "Save As", defaultPath: "Untitled.rvwork" }),
      "C:\\work\\Alpha.rvwork",
    );
    assert.equal(globalThis.window.__TAURI_DIALOG__.calls.at(-1).kind, "save");

    await emitDesktopEvent("runvil:workspace-opened", { path: "C:\\work\\Alpha.rvwork" });
    assert.equal(globalThis.window.__TAURI_EVENTS__.emitted.length, 1);

    globalThis.window.__TAURI_EVENTS__.fail = true;
    await emitDesktopEvent("runvil:workspace-opened", { path: "C:\\work\\Beta.rvwork" });
    assert.equal(warnings.length, 1);

    await quitDesktop();
    assert.deepEqual(globalThis.window.__TAURI_CORE__.calls, ["quit"]);
    globalThis.window.__TAURI_CORE__.fail = true;
    await quitDesktop();
    assert.equal(warnings.length, 2);

    const marker = { name: "prompt.md" };
    postDesktopDroppedFiles({ length: 1, 0: marker });
    assert.equal(posted.length, 1);
    assert.equal(posted[0].message, "workspace-drop");
    assert.deepEqual(posted[0].objects, [marker]);

    const drops = [];
    const sub = onDesktopFileDrop((paths) => drops.push(paths));
    target.dispatchEvent(new CustomEvent("runvil:file-drop", { detail: { paths: ["C:\\a.md"] } }));
    target.dispatchEvent(new CustomEvent("runvil:file-drop", { detail: { paths: [] } }));
    assert.deepEqual(drops, [["C:\\a.md"]]);
    sub.dispose();
    target.dispatchEvent(new CustomEvent("runvil:file-drop", { detail: { paths: ["C:\\b.md"] } }));
    assert.deepEqual(drops, [["C:\\a.md"]]);
  } finally {
    console.warn = realWarn;
    globalThis.window = prevWindow;
  }
});
