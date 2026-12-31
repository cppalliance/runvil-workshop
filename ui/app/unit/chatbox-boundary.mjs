// The chat box boundary guard: `src/chatbox/` is an isolated component -
// it imports only sibling `./*` modules, `@workshop/platform/lifecycle`,
// `@workshop/look/icons`, `@workshop/look/dropdown.css`, skin tokens through CSS,
// and `@tiptap/*`. Walks every file in `src/chatbox/` and fails on any
// relative parent import (`../`), any `@workshop/platform/` module other than
// `lifecycle`, or the string `grant`.
// Run: node --test ui/app/unit/chatbox-boundary.mjs
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const chatboxDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "src", "chatbox");

const FORBIDDEN = [
  { name: "a relative parent import out of src/chatbox/", pattern: /["'`]\.\.\// },
  {
    name: "an import from @workshop/platform other than lifecycle",
    pattern: new RegExp('"' + "@workshop/platform/" + "(?!" + "lifecycle" + '")'),
  },
  { name: "the owning part's access-control vocabulary", pattern: ["gr", "ant"].join("") },
];

function checkLines(relativeFile, text) {
  const offenders = [];
  text.split("\n").forEach((line, index) => {
    for (const { name, pattern } of FORBIDDEN) {
      if (typeof pattern === "string" ? line.includes(pattern) : pattern.test(line)) {
        offenders.push(`${relativeFile}:${index + 1} (${name}): ${line.trim()}`);
      }
    }
  });
  return offenders;
}

const files = (await readdir(chatboxDir, { recursive: true, withFileTypes: true }))
  .filter((entry) => entry.isFile())
  .map((entry) => path.join(entry.parentPath ?? entry.path, entry.name))
  .sort();

test("the chatbox directory holds the component's files", () => {
  assert.ok(files.length > 0, "src/chatbox/ holds no files; the walk is broken");
});

test("no file under src/chatbox/ reaches into sibling areas or disallowed platform modules", async () => {
  const offenders = [];
  for (const file of files) {
    offenders.push(...checkLines(path.relative(chatboxDir, file), await readFile(file, "utf8")));
  }
  assert.deepEqual(offenders, [], `boundary violations:\n  ${offenders.join("\n  ")}`);
});

test("chatbox boundary guard catches forbidden edges", () => {
  assert.equal(checkLines("chat-box.ts", 'import { x } from "../agent/agent-session";').length, 1);
  assert.equal(checkLines("chat-box.ts", 'import { x } from "@workshop/platform/command-registry";').length, 1);
  assert.equal(checkLines("chat-box.ts", 'import { Disposable } from "@workshop/platform/lifecycle";').length, 0);
});
