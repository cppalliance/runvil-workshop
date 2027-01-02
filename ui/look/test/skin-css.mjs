// Stylesheet contract for @workshop/look referencing @runvil/look's --rv-*
// tokens directly with no alias bridge.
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

// No bare --cursor-* -> --rv-* alias bridge declarations remain in ui/look/tokens.css.
for (const [key, raw] of Object.entries(collectRootTokens(wsCss, ":root"))) {
  check(`${key} is not a bare --cursor-* bridge alias`, !(key.startsWith("--cursor-") && /^var\(--rv-[a-z0-9-]+\)$/.test(raw)));
  const resolved = resolve(raw, darkTokens);
  check(`${key} resolves without missing variables`, !resolved.includes("UNRESOLVED("));
}

// Amber & Steel invariants from @runvil/look.
check("dark --rv-bg is #0e1013", resolve(darkTokens["--rv-bg"], darkTokens).toLowerCase() === "#0e1013");
check("dark --rv-surface is #16181c", resolve(darkTokens["--rv-surface"], darkTokens).toLowerCase() === "#16181c");
check("dark --rv-accent is #e4b570", resolve(darkTokens["--rv-accent"], darkTokens).toLowerCase() === "#e4b570");
check("dark --rv-red is #df5b4e", resolve(darkTokens["--rv-red"], darkTokens).toLowerCase() === "#df5b4e");
check("dark --rv-green is #66ca8b", resolve(darkTokens["--rv-green"], darkTokens).toLowerCase() === "#66ca8b");
check("dark --rv-led is #57df52", resolve(darkTokens["--rv-led"], darkTokens).toLowerCase() === "#57df52");
check("dark --rv-text is #f2efe9", resolve(darkTokens["--rv-text"], darkTokens).toLowerCase() === "#f2efe9");
check("dark --focus-outline uses amber", resolve(darkTokens["--focus-outline"], darkTokens).toLowerCase().includes("#e4b570"));

check("light --rv-bg is #f5f3ee", resolve(lightTokens["--rv-bg"], lightTokens).toLowerCase() === "#f5f3ee");
check("light --rv-accent is #c97810", resolve(lightTokens["--rv-accent"], lightTokens).toLowerCase() === "#c97810");
check("light --rv-red is #c9382a", resolve(lightTokens["--rv-red"], lightTokens).toLowerCase() === "#c9382a");
check("light --rv-green is #18864a", resolve(lightTokens["--rv-green"], lightTokens).toLowerCase() === "#18864a");

if (failures.length > 0) {
  console.error(`skin-css: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("skin-css: all assertions passed");
