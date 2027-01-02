// Unit test for the Phosphor (regular) icon strings (icons.ts). Bundles the
// module with esbuild, imports it via a data URL under jsdom, and asserts that
// every exported icon keeps its expected pixel size, uses the 256-unit viewBox,
// fills with currentColor, and carries no stroke attributes.
// Run: node test/icons.mjs (from ui/look).
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as esbuild from "esbuild";
import { JSDOM } from "jsdom";

const lookDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

const dom = new JSDOM("", { url: "http://127.0.0.1:7910/" });
globalThis.window = dom.window;
globalThis.document = dom.window.document;

const result = await esbuild.build({
  entryPoints: [path.join(lookDir, "icons.ts")],
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
});
const code = result.outputFiles[0].text;
const icons = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);

const failures = [];
function check(name, condition) {
  if (!condition) failures.push(name);
}

const expectedSizes = {
  ICON_FOLDER_PLUS: 15,
  ICON_TRASH_2: 15,
  ICON_MIC: 16,
  ICON_SEND: 16,
  ICON_CLOSE: 16,
  ICON_CHEVRON_RIGHT: 16,
  ICON_CHEVRON_DOWN: 16,
  ICON_STOP_CIRCLE: 16,
  ICON_ADD: 16,
  ICON_HISTORY: 16,
  ICON_ELLIPSIS: 16,
  ICON_WARNING: 16,
  ICON_INFO: 16,
  ICON_ERROR: 16,
  ICON_CHECK: 16,
  ICON_COPY: 16,
  ICON_AGENT: 16,
  ICON_CHECKLIST: 16,
  ICON_BUG: 16,
  ICON_LAYERS: 16,
  ICON_ASK: 16,
  ICON_FILE: 16,
  ICON_FILE_CODE: 16,
  ICON_FILE_MEDIA: 16,
  ICON_FILE_TEXT: 16,
  ICON_FOLDER: 16,
  ICON_GLOBE: 16,
  ICON_LINK: 16,
  ICON_SYMBOL_KEYWORD: 16,
  ICON_LAYOUT_SIDEBAR_LEFT: 16,
  ICON_LAYOUT_SIDEBAR_RIGHT: 16,
};

check(
  "the module exports exactly the icon names the surfaces import",
  Object.keys(icons).sort().join(",") === Object.keys(expectedSizes).sort().join(","),
);

const container = dom.window.document.createElement("div");
for (const [name, size] of Object.entries(expectedSizes)) {
  const value = icons[name];
  check(`${name} is a non-empty string`, typeof value === "string" && value.length > 0);
  if (typeof value !== "string") continue;

  container.innerHTML = value;
  const svg = container.firstElementChild;
  check(`${name} parses to a single svg element`, container.children.length === 1 && svg?.tagName.toLowerCase() === "svg");
  if (!svg || svg.tagName.toLowerCase() !== "svg") continue;

  check(`${name} keeps its width of ${size}`, svg.getAttribute("width") === String(size));
  check(`${name} keeps its height of ${size}`, svg.getAttribute("height") === String(size));
  check(`${name} uses the 256-unit Phosphor viewBox`, svg.getAttribute("viewBox") === "0 0 256 256");
  check(`${name} is a filled glyph in currentColor`, svg.getAttribute("fill") === "currentColor");
  check(`${name} carries no stroke attributes`, svg.getAttribute("stroke") === null);
  check(`${name} contains at least one drawing element`, svg.children.length > 0);
}

if (failures.length > 0) {
  console.error(`icons: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("icons: all assertions passed");
