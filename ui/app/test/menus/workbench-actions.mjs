// Exercise workbench commands through their real registries and dispatcher.
// Only the native APIs, dock and status bar are stand-ins.
import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import * as esbuild from "esbuild";
import { JSDOM } from "jsdom";

const testDir = path.join(import.meta.dirname, "..");

const bundle = await esbuild.build({
  stdin: {
    contents: `
      import "./src/shell/chrome.contribution.ts";
      import "./src/layout/layout.contribution.ts";
      import "./src/workspace/workspace.contribution.ts";
      import "./src/status/status.contribution.ts";
      import "./src/agent/agent.contribution.ts";
      export { Commands } from "@workshop/platform/command-registry";
      export { Menus } from "@workshop/platform/menu-registry";
      export { KeybindingsRegistry } from "@workshop/platform/keybinding-registry";
      export { CONTEXT_KEY_SERVICE } from "@workshop/platform/context-key-service";
      export { getService, registerService } from "@workshop/platform/service-registry";
      export { STATUS_BAR } from "@workshop/platform/status-bar";
      export { KeybindingDispatcher } from "./src/layout/keybinding-dispatcher.ts";
      export { initZones } from "./src/layout/zones.ts";
      export { getZoom } from "./src/shell/zoom.ts";
    `,
    resolveDir: path.join(testDir, ".."),
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
  loader: { ".css": "empty" },
  alias: {
    "@tauri-apps/plugin-dialog": path.join(testDir, "helpers/tauri-dialog-stub.mjs"),
    "@tauri-apps/api/window": path.join(testDir, "helpers/tauri-window-stub.mjs"),
    "@tauri-apps/api/webviewWindow": path.join(testDir, "helpers/tauri-webview-stub.mjs"),
  },
});

const { window } = new JSDOM("<!doctype html><html><body></body></html>", {
  url: "http://127.0.0.1:7912/",
  pretendToBeVisual: true,
});
for (const key of [
  "document", "navigator", "HTMLElement", "HTMLButtonElement", "Node", "Element",
  "MutationObserver", "getComputedStyle", "requestAnimationFrame", "cancelAnimationFrame",
]) {
  if (!(key in globalThis) && key in window) globalThis[key] = window[key];
}
globalThis.window = window;
globalThis.Event = window.Event;
globalThis.CustomEvent = window.CustomEvent;

const bundlePath = path.join(os.tmpdir(), `runvil-workbench-actions-${process.pid}.mjs`);
await writeFile(bundlePath, bundle.outputFiles[0].text);
const {
  Commands, Menus, KeybindingsRegistry, CONTEXT_KEY_SERVICE, getService, registerService,
  STATUS_BAR, KeybindingDispatcher, initZones, getZoom,
} = await import(pathToFileURL(bundlePath).href);

const contextKeys = getService(CONTEXT_KEY_SERVICE);
const visible = contextKeys.createKey("statusBarVisible", true);
let barVisible = true;
registerService(STATUS_BAR, () => ({
  get isVisible() { return barVisible; },
  setVisible(value) {
    barVisible = value;
    visible.set(value);
  },
}));

const panels = new Map();
const groups = new Map();
const listener = () => ({ dispose() {} });
initZones({
  panels: [],
  groups: [],
  getPanel: (id) => panels.get(id),
  getGroup: (id) => groups.get(id),
  addPanel: (opts) => {
    const api = { isVisible: true, setVisible(value) { api.isVisible = value; } };
    const group = { id: `g-${opts.id}`, api };
    groups.set(group.id, group);
    const panel = { ...opts, group, api: { setActive() {} }, view: { content: {} } };
    panels.set(panel.id, panel);
    return panel;
  },
  removePanel: (panel) => panels.delete(panel.id),
  onDidMovePanel: listener,
  onDidRemovePanel: listener,
  onWillMutateLayout: listener,
  onDidMutateLayout: listener,
  onDidLayoutChange: listener,
});

const titles = (menu) => Menus.getMenuItems(menu).map((row) => Commands.lookup(row.command)?.title);
assert.deepEqual(titles("menubar/view/appearance"), [
  "Full Screen", "Primary Side Bar", "Secondary Side Bar", "Status Bar", "Zoom In", "Zoom Out", "Reset Zoom",
]);
assert.ok(titles("menubar/file").includes("New Agents Window"));
assert.ok(titles("menubar/file").includes("Close Window"));
assert.ok(titles("menubar/help").includes("About"));
const palette = new Set(Menus.getMenuItems("commandPalette").map((row) => row.command));
for (const id of [
  "workbench.action.toggleFullScreen", "workbench.action.closeWindow", "workbench.action.zoomIn",
  "workbench.action.zoomOut", "workbench.action.zoomReset", "workbench.action.showAboutDialog",
  "workbench.view.explorer", "workbench.action.toggleSidebarVisibility", "workbench.action.toggleAuxiliaryBar",
  "workbench.action.toggleStatusbarVisibility", "workbench.action.newAgentsWindow", "composer.refreshModels",
]) {
  assert.ok(palette.has(id), `${id} reaches the command palette`);
}
const label = (id) => KeybindingsRegistry.lookupKeybinding(id)?.getLabel();
assert.equal(label("workbench.action.zoomReset"), "Ctrl+NumPad0");
assert.equal(label("workbench.action.toggleFullScreen"), "F11");
assert.equal(label("workbench.action.newAgentsWindow"), "Ctrl+Alt+N");
assert.equal(label("workbench.view.explorer"), "Ctrl+Shift+E");
assert.equal(label("workbench.action.toggleAuxiliaryBar"), "Ctrl+Alt+B");

const dispatcher = new KeybindingDispatcher({ status: { show() {}, clear() {} } });
function press(key, code, ctrlKey = true, shiftKey = false) {
  const event = new window.KeyboardEvent("keydown", {
    key, code, ctrlKey, shiftKey, bubbles: true, cancelable: true,
  });
  window.document.dispatchEvent(event);
  return event.defaultPrevented;
}

assert.equal(press(",", "Comma"), false, "Ctrl+, is available to the editor");
assert.equal(getZoom(), 1);
for (const [key, code, expected, shift] of [
  ["=", "Equal", 1.2], ["+", "Equal", 1.44, true], ["-", "Minus", 1.2],
  ["0", "Numpad0", 1], ["+", "NumpadAdd", 1.2], ["-", "NumpadSubtract", 1],
  ["=", "Equal", 1.2], ["0", "Digit0", 1],
]) {
  assert.ok(press(key, code, true, shift), `zoom consumes ${code}`);
  assert.equal(getZoom(), expected);
}
assert.notEqual(window.document.documentElement.style.zoom, "");

await Commands.execute("workbench.action.quit");
window.__TAURI_INTERNALS__ = {};
for (const fullscreen of [true, false]) {
  press("F11", "F11", false);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(window.__TAURI_STUB__.fullscreen, fullscreen);
}
await Commands.execute("workbench.action.closeWindow");
assert.ok(window.__TAURI_STUB__.calls.includes("close"));
await Commands.execute("workbench.action.showAboutDialog");
window.document.querySelector(".ws-about-dialog__close").click();
assert.equal(window.document.querySelector(".ws-about-dialog"), null);

await Commands.execute("workbench.action.newAgentsWindow");
const chats = [...panels.values()].filter((panel) => panel.id.startsWith("agent:"));
assert.equal(chats.length, 1);
assert.equal(typeof chats[0].params.instance, "string");
for (const value of [false, true]) {
  await Commands.execute("workbench.action.toggleAuxiliaryBar");
  assert.equal(chats[0].group.api.isVisible, value);
  assert.equal(contextKeys.getValue("auxiliaryBarVisible"), value);
  await Commands.execute("workbench.action.toggleSidebarVisibility");
  assert.equal(panels.has("tree"), !value);
  assert.equal(contextKeys.getValue("sideBarVisible"), !value);
  await Commands.execute("workbench.action.toggleStatusbarVisibility");
  assert.equal(barVisible, value);
  assert.equal(contextKeys.getValue("statusBarVisible"), value);
}
dispatcher.dispose();
window.close();
