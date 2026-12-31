// Stylesheet import boundary guard: TypeScript imports TypeScript, while
// `ui/src/app.css` imports CSS.
// 1. Zero `.ts` files in `ui/src/`, `ui/look/`, or `ui/platform/` import a
//    `.css` specifier, and no ambient `css.d.ts` exists.
// 2. Every `.css` file in `ui/look/` (`@workshop/look/<name>.css`) and
//    `ui/src/<area>/` (`./<area>/<name>.css`) is `@import`ed in
//    `ui/src/app.css`, so no colocated stylesheet is ever orphaned.
// Run: node --test ui/unit/css-imports.mjs
import assert from "node:assert/strict";
import { access, readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const unitDir = path.dirname(fileURLToPath(import.meta.url));
const uiDir = path.resolve(unitDir, "..");

const SKIP_DIRS = new Set(["node_modules", "dist", "test"]);

const TS_IMPORT_PATTERNS = [
  /^\s*(?:import|export)\b[^;"'`]*?\bfrom\s*["'`]([^"'`]+)["'`]/gm,
  /^\s*import\s*["'`]([^"'`]+)["'`]/gm,
  /\bimport\s*\(\s*["'`]([^"'`]+)["'`]/g,
  /\brequire\s*\(\s*["'`]([^"'`]+)["'`]/g,
];

const CSS_IMPORT_PATTERN = /@import\s+(?:url\(\s*)?["']?([^"')\s;]+)/g;

function blankComments(source) {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, (block) => block.replace(/[^\n]/g, " "))
    .replace(/(^|[^:])\/\/.*$/gm, "$1");
}

export function scanTsCssImports(relativeToUi, source) {
  const normalized = relativeToUi.replaceAll("\\", "/");
  const cleaned = blankComments(source);
  const offenders = [];
  for (const pattern of TS_IMPORT_PATTERNS) {
    for (const match of cleaned.matchAll(pattern)) {
      const specifier = match[1];
      if (specifier.endsWith(".css")) {
        const line = cleaned.slice(0, match.index).split("\n").length;
        offenders.push(`ui/${normalized}:${line} imports stylesheet "${specifier}"`);
      }
    }
  }
  return offenders;
}

export function extractAppCssImports(appCssSource) {
  const cleaned = appCssSource.replace(/\/\*[\s\S]*?\*\//g, "");
  return [...cleaned.matchAll(CSS_IMPORT_PATTERN)].map((match) => match[1]);
}

export function findOrphanStylesheets(appCssSource, expectedSpecifiers) {
  const imported = new Set(extractAppCssImports(appCssSource));
  return expectedSpecifiers.filter((specifier) => !imported.has(specifier));
}

async function collectFiles(dir, extension) {
  const out = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) {
        out.push(...(await collectFiles(full, extension)));
      }
    } else if (entry.isFile() && entry.name.endsWith(extension)) {
      out.push(full);
    }
  }
  return out.sort();
}

async function fileExists(target) {
  try {
    await access(target);
    return true;
  } catch {
    return false;
  }
}

test("no TypeScript source in src, look, or platform imports CSS or declares *.css modules", async () => {
  const roots = ["src", "look", "platform"].map((dir) => path.join(uiDir, dir));
  const tsFiles = (await Promise.all(roots.map((dir) => collectFiles(dir, ".ts")))).flat();
  assert.ok(tsFiles.length > 0, "expected TypeScript sources under ui/");

  const offenders = [];
  for (const file of tsFiles) {
    const rel = path.relative(uiDir, file).replaceAll("\\", "/");
    if (path.basename(file) === "css.d.ts") {
      offenders.push(`ui/${rel} declares ambient CSS imports`);
      continue;
    }
    offenders.push(...scanTsCssImports(rel, await readFile(file, "utf8")));
  }

  for (const ambient of ["src/css.d.ts", "look/css.d.ts", "platform/css.d.ts"]) {
    if (await fileExists(path.join(uiDir, ambient))) {
      offenders.push(`ui/${ambient} must not exist`);
    }
  }

  assert.deepEqual(
    offenders,
    [],
    `TypeScript CSS import violations:\n  ${offenders.join("\n  ")}`,
  );
});

test("ui/src/app.css imports every stylesheet in ui/look/ and ui/src/<area>/", async () => {
  const appCssPath = path.join(uiDir, "src", "app.css");
  const appCssSource = await readFile(appCssPath, "utf8");

  const lookCssFiles = await collectFiles(path.join(uiDir, "look"), ".css");
  const srcCssFiles = (await collectFiles(path.join(uiDir, "src"), ".css")).filter(
    (file) => file !== appCssPath,
  );
  assert.ok(lookCssFiles.length > 0, "expected .css files in ui/look/");
  assert.ok(srcCssFiles.length > 0, "expected colocated .css files in ui/src/<area>/");

  const expectedSpecifiers = [
    ...lookCssFiles.map((file) => `@workshop/look/${path.basename(file)}`),
    ...srcCssFiles.map(
      (file) => `./${path.relative(path.join(uiDir, "src"), file).replaceAll("\\", "/")}`,
    ),
  ];

  const orphans = findOrphanStylesheets(appCssSource, expectedSpecifiers);
  assert.deepEqual(
    orphans,
    [],
    `stylesheets missing from ui/src/app.css:\n  ${orphans.join("\n  ")}`,
  );
});

test("negative check: TypeScript CSS imports and unimported stylesheets fail", () => {
  assert.equal(scanTsCssImports("src/agent/mode-chip.ts", 'import "./mode-chip.css";\n').length, 1);
  assert.equal(
    scanTsCssImports("src/chatbox/typeahead-popup.ts", 'import "@workshop/look/dropdown.css";\n')
      .length,
    1,
  );
  assert.equal(
    scanTsCssImports("look/toast.ts", 'const sheet = await import("./toast.css");\n').length,
    1,
  );
  assert.deepEqual(
    scanTsCssImports("src/agent/mode-chip.ts", '// "./mode-chip.css" lives in app.css\nimport { x } from "./y";\n'),
    [],
  );

  const sampleAppCss = [
    '@import "dockview/dist/styles/dockview.css" layer(vendor);',
    '@import "@workshop/look/tokens.css";',
    '@import "./agent/agent-session.css";',
  ].join("\n");
  assert.deepEqual(
    findOrphanStylesheets(sampleAppCss, [
      "@workshop/look/tokens.css",
      "./agent/agent-session.css",
      "./agent/orphan.css",
    ]),
    ["./agent/orphan.css"],
  );
});
