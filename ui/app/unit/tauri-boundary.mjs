// Native desktop boundary guard: 100% of `@tauri-apps/*` imports (static,
// type-only, and dynamic `import(...)`), `window.__TAURI_INTERNALS__`
// probes, and `chrome.webview` / `chrome?.webview` bridges across
// `ui/app/src/`, `ui/look/`, and `ui/platform/` must stay isolated inside
// `ui/app/src/shell/`.
// Run: node --test ui/app/unit/tauri-boundary.mjs
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const unitDir = path.dirname(fileURLToPath(import.meta.url));
const uiWorkspaceDir = path.resolve(unitDir, "..", "..");

const SOURCE_EXTENSIONS = new Set([".ts", ".tsx", ".js", ".mjs", ".cjs", ".mts", ".cts"]);
const SKIP_DIRS = new Set(["node_modules", "dist", "test"]);

// Spelled from fragments so moving or quoting this file never trips itself.
const TAURI_SPECIFIER = new RegExp(`["'\`]@${["tauri", "apps"].join("-")}(?:/|["'\`])`);
const TAURI_INTERNALS = new RegExp(["__TAURI", "INTERNALS__"].join("_"));
const WEBVIEW_BRIDGE = new RegExp(`\\b${["chrome", "webview"].join("\\s*(?:\\?\\.|\\.)\\s*")}\\b`);

/** Strips block and line comments while keeping line numbers intact. */
function blankComments(source) {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, (block) => block.replace(/[^\n]/g, " "))
    .replace(/(^|[^:])\/\/.*$/gm, "$1");
}

/**
 * Checks one file (relative to `ui/`, forward-slashed) for `@tauri-apps/*`
 * specifiers, `__TAURI_INTERNALS__`, or `chrome.webview` outside `app/src/shell/`.
 */
export function scanFileForTauriViolations(relativeToUi, source) {
  const normalized = relativeToUi.replaceAll("\\", "/");
  if (normalized.startsWith("app/src/shell/")) {
    return [];
  }
  const offenders = [];
  const cleaned = blankComments(source);
  cleaned.split("\n").forEach((line, index) => {
    if (TAURI_SPECIFIER.test(line)) {
      offenders.push(
        `ui/${normalized}:${index + 1} (@tauri-apps/* outside app/src/shell/): ${line.trim()}`,
      );
    } else if (TAURI_INTERNALS.test(line)) {
      offenders.push(
        `ui/${normalized}:${index + 1} (__TAURI_INTERNALS__ outside app/src/shell/): ${line.trim()}`,
      );
    } else if (WEBVIEW_BRIDGE.test(line)) {
      offenders.push(
        `ui/${normalized}:${index + 1} (chrome.webview outside app/src/shell/): ${line.trim()}`,
      );
    }
  });
  return offenders;
}

async function collectSources(dir) {
  const results = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) {
        results.push(...(await collectSources(full)));
      }
    } else if (entry.isFile() && SOURCE_EXTENSIONS.has(path.extname(entry.name))) {
      results.push(full);
    }
  }
  return results;
}

test("only ui/app/src/shell/ imports @tauri-apps/* or probes __TAURI_INTERNALS__ or chrome.webview", async () => {
  const roots = [
    path.join(uiWorkspaceDir, "app", "src"),
    path.join(uiWorkspaceDir, "look"),
    path.join(uiWorkspaceDir, "platform"),
  ];
  const files = (await Promise.all(roots.map(collectSources))).flat().sort();
  assert.ok(files.length > 0, "the walk found no UI source files");

  const shellTauriFiles = [];
  const offenders = [];
  for (const file of files) {
    const rel = path.relative(uiWorkspaceDir, file).replaceAll("\\", "/");
    const text = await readFile(file, "utf8");
    if (rel.startsWith("app/src/shell/") && TAURI_SPECIFIER.test(blankComments(text))) {
      shellTauriFiles.push(rel);
    }
    offenders.push(...scanFileForTauriViolations(rel, text));
  }

  assert.ok(
    shellTauriFiles.length > 0,
    "expected app/src/shell/ to hold the desktop @tauri-apps/* adapters",
  );
  assert.deepEqual(
    offenders,
    [],
    `forbidden Tauri boundary edges:\n  ${offenders.join("\n  ")}`,
  );
});

test("negative check: static, type-only, dynamic, and sibling-package Tauri imports fail", () => {
  // Static value import outside shell/ fails.
  assert.equal(
    scanFileForTauriViolations(
      "app/src/workspace/file-actions.ts",
      'import { open } from "@tauri-apps/plugin-dialog";\n',
    ).length,
    1,
  );
  // Type-only import outside shell/ fails.
  assert.equal(
    scanFileForTauriViolations(
      "app/src/layout/zones.ts",
      "import type { Window } from '@tauri-apps/api/window';\n",
    ).length,
    1,
  );
  // Dynamic await import(...) outside shell/ fails.
  assert.equal(
    scanFileForTauriViolations(
      "app/src/workspace/workspace-document.contribution.ts",
      'const { emit } = await import("@tauri-apps/api/event");\n',
    ).length,
    1,
  );
  // Reusable workspace packages (look, platform) importing @tauri-apps/* fail.
  assert.equal(
    scanFileForTauriViolations(
      "platform/lifecycle.ts",
      'const mod = await import(`@tauri-apps/api/core`);\n',
    ).length,
    1,
  );
  assert.equal(
    scanFileForTauriViolations(
      "look/modal.ts",
      'import "@tauri-apps/api";\n',
    ).length,
    1,
  );
  // Direct __TAURI_INTERNALS__ check outside shell/ fails.
  assert.equal(
    scanFileForTauriViolations(
      "app/src/run/run-panel.ts",
      "if (window.__TAURI_INTERNALS__ !== undefined) {}\n",
    ).length,
    1,
  );
  // Direct chrome.webview and chrome?.webview probes outside shell/ fail.
  assert.equal(
    scanFileForTauriViolations(
      "app/src/workspace/workspace-drops.ts",
      'window.chrome.webview.postMessage("workspace-drop");\n',
    ).length,
    1,
  );
  assert.equal(
    scanFileForTauriViolations(
      "app/src/workspace/workspace-drops.ts",
      'const bridge = window.chrome?.webview;\n',
    ).length,
    1,
  );
  // Inside app/src/shell/, static/dynamic @tauri-apps/* imports and chrome.webview are allowed.
  assert.deepEqual(
    scanFileForTauriViolations(
      "app/src/shell/native-dialogs.ts",
      'import { invoke } from "@tauri-apps/api/core";\nconst d = await import("@tauri-apps/plugin-dialog");\nconst b = window.chrome?.webview;\n',
    ),
    [],
  );
});
