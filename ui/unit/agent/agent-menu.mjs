// The chat history menu shows live titles and dispatches by session id.
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import * as esbuild from "esbuild";

const testDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

const bundle = await esbuild.build({
  entryPoints: [path.join(testDir, "../src/agent/agent-menu.ts")],
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
});

const { chatHistoryItems } = await import(
  `data:text/javascript,${encodeURIComponent(bundle.outputFiles[0].text)}`
);

test("empty history restores focus to the trigger", () => {
  let focused = false;
  const items = chatHistoryItems([], null, { empty: () => { focused = true; } });
  assert.deepEqual(items.map((item) => item.label), ["No chat history"]);
  items[0].onClick();
  assert.equal(focused, true);
});

test("matching titles stay distinct for selection, opening and deletion", () => {
  const chats = ["newer", "older"].map((session) => ({ session, title: "Hi", agent: "chat" }));
  const actions = [];
  const items = chatHistoryItems(chats, "older", {
    open: (session) => actions.push(["open", session]),
    contextMenu: (...args) => actions.push(["menu", ...args]),
  });
  assert.deepEqual(items.map(({ label, key, current }) => [label, key, current]), [
    ["Hi", "newer", false],
    ["Hi", "older", true],
  ]);
  assert.ok(items.every((item) => item.description === undefined));
  const row = {};
  const point = { x: 3, y: 7 };
  items[0].onClick();
  items[1].onContextMenu(row, point);
  assert.deepEqual(actions, [["open", "newer"], ["menu", "older", row, point]]);
});
