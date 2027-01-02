// Stylesheet contract for the @workshop/look Amber & Steel token bridge:
// resolves every var() reference across @runvil/look/src/tokens.css and
// ui/look/tokens.css so no token is dangling and the dark/light palettes
// match the shared Amber & Steel design system.
// Run: node test/skin-css.mjs (from ui/look).
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const lookDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const rvTokensPath = path.join(lookDir, "..", "node_modules", "@runvil", "look", "src", "tokens.css");

const failures = [];
function check(name, condition) {
  if (!condition) failures.push(name);
}

const flat = (text) => text.replace(/\s+/g, " ").trim();
const stripComments = (css) => css.replace(/\/\*[\s\S]*?\*\//g, "");

function collectRootTokens(css, selector) {
  const out = {};
  for (const match of stripComments(css).matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const selectors = match[1].split(",").map(flat);
    if (!selectors.includes(selector)) continue;
    for (const declaration of match[2].split(";")) {
      const colon = declaration.indexOf(":");
      if (colon < 0) continue;
      const key = declaration.slice(0, colon).trim();
      if (key.startsWith("--")) {
        out[key] = flat(declaration.slice(colon + 1));
      }
    }
  }
  return out;
}

function resolve(value, table, depth = 0) {
  if (value === undefined || depth > 16) return value;
  return value.replace(/var\(\s*(--[a-z0-9-]+)\s*(?:,\s*((?:[^()]|\([^()]*\))*))?\)/gi, (_, name, fallback) => {
    const known = table[name];
    if (known !== undefined) return resolve(known, table, depth + 1);
    return fallback === undefined ? `UNRESOLVED(${name})` : resolve(flat(fallback), table, depth + 1);
  });
}

const rvCss = await readFile(rvTokensPath, "utf8");
const wsCss = await readFile(path.join(lookDir, "tokens.css"), "utf8");

const darkTokens = {
  ...collectRootTokens(rvCss, ":root"),
  ...collectRootTokens(wsCss, ":root"),
};
const lightTokens = {
  ...darkTokens,
  ...collectRootTokens(rvCss, ':root[data-theme="light"]'),
};

// Every var(--...) used in ui/look/tokens.css must resolve cleanly.
for (const [key, raw] of Object.entries(collectRootTokens(wsCss, ":root"))) {
  const resolved = resolve(raw, darkTokens);
  check(`${key} resolves without missing variables`, !resolved.includes("UNRESOLVED("));
}

// Amber & Steel dark palette invariants.
check("dark --bg is steel canvas #0e1013", resolve(darkTokens["--bg"], darkTokens).toLowerCase() === "#0e1013");
check("dark --bg-elevated is #16181c", resolve(darkTokens["--bg-elevated"], darkTokens).toLowerCase() === "#16181c");
check("dark --accent is amber #e4b570", resolve(darkTokens["--accent"], darkTokens).toLowerCase() === "#e4b570");
check("dark --cursor-accent aliases amber #e4b570", resolve(darkTokens["--cursor-accent"], darkTokens).toLowerCase() === "#e4b570");
check("dark --danger is brick red #df5b4e", resolve(darkTokens["--danger"], darkTokens).toLowerCase() === "#df5b4e");
check("dark --color-green is #66ca8b", resolve(darkTokens["--color-green"], darkTokens).toLowerCase() === "#66ca8b");
check("dark --led-green is #57df52", resolve(darkTokens["--led-green"], darkTokens).toLowerCase() === "#57df52");
check("dark --text is warm off-white #f2efe9", resolve(darkTokens["--text"], darkTokens).toLowerCase() === "#f2efe9");
check("dark --focus-outline uses amber", resolve(darkTokens["--focus-outline"], darkTokens).toLowerCase().includes("#e4b570"));

// Amber & Steel light palette invariants.
check("light --bg is warm paper #f5f3ee", resolve(lightTokens["--bg"], lightTokens).toLowerCase() === "#f5f3ee");
check("light --accent is luminous amber #c97810", resolve(lightTokens["--accent"], lightTokens).toLowerCase() === "#c97810");
check("light --danger is brick red #c9382a", resolve(lightTokens["--danger"], lightTokens).toLowerCase() === "#c9382a");
check("light --color-green is emerald #18864a", resolve(lightTokens["--color-green"], lightTokens).toLowerCase() === "#18864a");

if (failures.length > 0) {
  console.error(`skin-css: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("skin-css: all assertions passed");
