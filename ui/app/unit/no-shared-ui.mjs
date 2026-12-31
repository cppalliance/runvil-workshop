// The fork guard: the Workshop UI takes its visual layer from
// `@workshop/look`, never from `crates/shared-ui`.
// Walks every file under `src/`, `unit/`, and `test/` and fails on any line
// that contains `shared-ui`, naming the file and line. This file is skipped:
// it has to spell the name it forbids. No jsdom: this is a source-text check.
// Run: node --test ui/app/unit/no-shared-ui.mjs
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const self = fileURLToPath(import.meta.url);
const uiDir = path.join(path.dirname(self), "..");
const FORBIDDEN = "shared-ui";

async function filesUnder(dir) {
  return (await readdir(dir, { recursive: true, withFileTypes: true }))
    .filter((entry) => entry.isFile())
    .map((entry) => path.join(entry.parentPath ?? entry.path, entry.name));
}

const files = [
  ...(await filesUnder(path.join(uiDir, "src"))),
  ...(await filesUnder(path.join(uiDir, "unit"))),
  ...(await filesUnder(path.join(uiDir, "test"))),
]
  .filter((file) => file !== self)
  .sort();

test("the walk reaches src/, unit/, and test/", () => {
  const roots = new Set(files.map((file) => path.relative(uiDir, file).split(path.sep)[0]));
  assert.ok(roots.has("src"), "the walk found no file under src/");
  assert.ok(roots.has("unit"), "the walk found no file under unit/ besides this guard");
  assert.ok(roots.has("test"), "the walk found no file under test/");
});

test("no file under src/, unit/, or test/ names shared-ui", async () => {
  const offenders = [];
  for (const file of files) {
    const lines = (await readFile(file, "utf8")).split("\n");
    lines.forEach((line, index) => {
      if (line.includes(FORBIDDEN)) {
        offenders.push(`${path.relative(uiDir, file)}:${index + 1}: ${line.trim()}`);
      }
    });
  }
  assert.deepEqual(offenders, [], `the Workshop UI names ${FORBIDDEN}:\n  ${offenders.join("\n  ")}`);
});
