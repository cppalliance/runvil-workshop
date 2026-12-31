// Scope header guard: every handwritten TypeScript source file across
// `ui/app/src/`, `ui/look/`, and `ui/platform/` (excluding ambient `.d.ts`
// declarations and `node_modules/`) must declare its single responsibility
// (`// Scope: ...`) and nearest neighbor boundary (`// Excludes: ...`) on
// lines 1-2.
// Run: node --test ui/app/unit/check-scope.mjs
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const unitDir = path.dirname(fileURLToPath(import.meta.url));
const uiWorkspaceDir = path.resolve(unitDir, "..", "..");

const SKIP_DIRS = new Set(["node_modules", "dist", "test"]);
export const SCOPE_PATTERN = /^\/\/ Scope: \S.+\r?\n\/\/ Excludes: \S.+/;

export function isScopedTypeScriptFile(fileName) {
  return fileName.endsWith(".ts") && !fileName.endsWith(".d.ts");
}

export function checkScopeHeader(relativeToUi, source) {
  const normalized = relativeToUi.replaceAll("\\", "/");
  if (SCOPE_PATTERN.test(source)) {
    return null;
  }
  return `ui/${normalized} must start with '// Scope: ...' and '// Excludes: ...' on lines 1-2`;
}

async function collectTypeScriptFiles(dir) {
  const results = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) {
        results.push(...(await collectTypeScriptFiles(full)));
      }
    } else if (entry.isFile() && isScopedTypeScriptFile(entry.name)) {
      results.push(full);
    }
  }
  return results;
}

test("every TypeScript module in app/src, look, and platform starts with Scope and Excludes on lines 1-2", async () => {
  const roots = [
    { label: "app/src", dir: path.join(uiWorkspaceDir, "app", "src") },
    { label: "look", dir: path.join(uiWorkspaceDir, "look") },
    { label: "platform", dir: path.join(uiWorkspaceDir, "platform") },
  ];

  const byRoot = await Promise.all(
    roots.map(async ({ label, dir }) => ({
      label,
      files: (await collectTypeScriptFiles(dir)).sort(),
    })),
  );

  for (const { label, files } of byRoot) {
    assert.ok(files.length > 0, `expected .ts files under ui/${label}/`);
  }

  const allFiles = byRoot.flatMap(({ files }) => files);
  const offenders = [];
  for (const file of allFiles) {
    const rel = path.relative(uiWorkspaceDir, file).replaceAll("\\", "/");
    const source = await readFile(file, "utf8");
    const violation = checkScopeHeader(rel, source);
    if (violation !== null) {
      offenders.push(violation);
    }
  }

  assert.deepEqual(
    offenders,
    [],
    `missing or malformed Scope/Excludes headers:\n  ${offenders.join("\n  ")}`,
  );
});

test("negative check: missing, empty, displaced, or reversed Scope/Excludes headers fail", () => {
  // Missing header altogether fails.
  assert.notEqual(
    checkScopeHeader("app/src/main.ts", 'import "./component.css";\n'),
    null,
  );
  // Missing Excludes line fails.
  assert.notEqual(
    checkScopeHeader(
      "platform/event.ts",
      "// Scope: Provide typed event subscriptions.\nexport class Emitter {}\n",
    ),
    null,
  );
  // Empty Scope body fails.
  assert.notEqual(
    checkScopeHeader(
      "look/progress.ts",
      "// Scope: \n// Excludes: Callers compute fractions.\n",
    ),
    null,
  );
  // Single-character Scope or Excludes body fails (\S.+ requires >= 2 chars starting with non-space).
  assert.notEqual(
    checkScopeHeader(
      "look/progress.ts",
      "// Scope: x\n// Excludes: Callers compute fractions.\n",
    ),
    null,
  );
  assert.notEqual(
    checkScopeHeader(
      "look/progress.ts",
      "// Scope: Render inline progress bars.\n// Excludes: \n",
    ),
    null,
  );
  // Header pushed below line 1 by a comment or blank line fails.
  assert.notEqual(
    checkScopeHeader(
      "look/dropdown.ts",
      "// Third-party comment first\n// Scope: Open floating menu.\n// Excludes: Callers own triggers.\n",
    ),
    null,
  );
  assert.notEqual(
    checkScopeHeader(
      "look/dropdown.ts",
      "\n// Scope: Open floating menu.\n// Excludes: Callers own triggers.\n",
    ),
    null,
  );
  // Reversed order (Excludes before Scope) fails.
  assert.notEqual(
    checkScopeHeader(
      "platform/result.ts",
      "// Excludes: App owns CatalogError.\n// Scope: Define Result<T, E>.\n",
    ),
    null,
  );
  // Ambient .d.ts files are excluded by the file filter.
  assert.equal(isScopedTypeScriptFile("css.d.ts"), false);
  assert.equal(isScopedTypeScriptFile("icons.ts"), true);
  // Valid LF and CRLF headers on lines 1-2 pass.
  assert.equal(
    checkScopeHeader(
      "platform/result.ts",
      "// Scope: Define the generic Result<T, E> union.\n// Excludes: App owns CatalogError.\n",
    ),
    null,
  );
  assert.equal(
    checkScopeHeader(
      "platform/result.ts",
      "// Scope: Define the generic Result<T, E> union.\r\n// Excludes: App owns CatalogError.\r\n",
    ),
    null,
  );
});
