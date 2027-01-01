// Unit test for Help > About (src/shell/chrome.contribution.ts and
// src/shell/about-dialog.ts): a 380px card with the product icon and a copy
// button beside the version, and beside the date once a build defines one
// (a bundle without the define has no date row), a "Copy version info"
// primary button that Enter activates, Close and Escape dismissing the card
// and returning focus to the invoker, and copy confirmations showing only
// when the clipboard write landed.
// Run: node --test test/shell/about-dialog.mjs
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as esbuild from "esbuild";
import { JSDOM } from "jsdom";
import { assertNoLeaks } from "../helpers/leak-check.mjs";

const uiDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

const dom = new JSDOM("", { url: "http://127.0.0.1:7910/" });
const { window } = dom;
globalThis.window = window;
globalThis.document = window.document;
globalThis.HTMLElement = window.HTMLElement;
globalThis.Element = window.Element;
globalThis.Node = window.Node;
globalThis.KeyboardEvent = window.KeyboardEvent;

const bundle = await esbuild.build({
  stdin: {
    contents: `
      import "./src/shell/chrome.contribution.ts";
      export * as lifecycle from "@workshop/platform/lifecycle";
      export { Commands } from "@workshop/platform/command-registry";
      export { showAboutDialog } from "./src/shell/about-dialog.ts";
    `,
    resolveDir: path.join(uiDir, ".."),
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
  loader: { ".css": "empty" },
  define: { __APP_VERSION__: JSON.stringify("0.2.0") },
});
const { lifecycle, Commands, showAboutDialog } = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString("base64")}`
);

// A second About bundle with a build date defined, the way a build that
// supplies __APP_BUILD_DATE__ would ship it.
const datedBundle = await esbuild.build({
  stdin: {
    contents: `export { showAboutDialog } from "./src/shell/about-dialog.ts";`,
    resolveDir: path.join(uiDir, ".."),
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "esm",
  platform: "browser",
  target: "es2022",
  logLevel: "silent",
  loader: { ".css": "empty" },
  define: {
    __APP_VERSION__: JSON.stringify("0.2.0"),
    __APP_BUILD_DATE__: JSON.stringify("2026-10-08"),
  },
});
const { showAboutDialog: showDatedAboutDialog } = await import(
  `data:text/javascript;base64,${Buffer.from(datedBundle.outputFiles[0].text).toString("base64")}`
);

const failures = [];
function check(name, condition) {
  if (!condition) failures.push(name);
}

const ABOUT = "workbench.action.showAboutDialog";
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

await assertNoLeaks(lifecycle, async () => {
  const clipboardWrites = [];
  let refuseWrites = false;
  const fakeNavigator = {
    clipboard: {
      writeText: async (text) => {
        if (refuseWrites) {
          throw new Error("NotAllowedError: clipboard write refused");
        }
        clipboardWrites.push(text);
      },
    },
  };
  const originalNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", {
    value: fakeNavigator,
    configurable: true,
    writable: true,
  });

  // The Help > About action opens the dialog, and Close dismisses it.
  check("the About action is registered", await Commands.execute(ABOUT));
  check("the dialog opens without an updater button", window.document.querySelector(".ws-about-dialog__check") === null);
  window.document.querySelector(".ws-about-dialog__close")?.click();
  check("Close dismisses the dialog", window.document.querySelector(".ws-about-dialog-overlay") === null);

  const invoker = window.document.createElement("button");
  window.document.body.appendChild(invoker);
  invoker.focus();
  const about = showAboutDialog();
  const card = window.document.querySelector(".ws-about-dialog");
  check(
    "the About card is a modal dialog named by its title",
    card?.getAttribute("role") === "dialog" &&
      card?.getAttribute("aria-modal") === "true" &&
      card?.getAttribute("aria-labelledby") === card?.querySelector("h2")?.id,
  );
  const icon = card?.querySelector(".ws-about-dialog__icon");
  check(
    "the About card shows the decorative product icon",
    icon?.tagName === "IMG" && icon?.getAttribute("src") === "/icons/runvil-icon.png" && icon?.getAttribute("alt") === "",
  );
  const field = (name) => card?.querySelector(`.ws-about-dialog__row[data-field="${name}"]`);
  check(
    "the version row shows the running version",
    field("version")?.querySelector(".ws-about-dialog__value")?.textContent === "0.2.0",
  );
  check(
    "a bundle without a build date shows no date row, not an Unknown one",
    field("date") === null && !card?.textContent?.includes("Unknown"),
  );
  const copyVersion = field("version")?.querySelector("button");
  check("the version row has a labelled copy button", copyVersion?.getAttribute("aria-label") === "Copy version");
  const copyIconHtml = copyVersion?.innerHTML;
  copyVersion?.click();
  await flush();
  check("the version's copy button copies the version", clipboardWrites.at(-1) === "0.2.0");
  check("a landed copy swaps the row's icon to the check", copyVersion?.innerHTML !== copyIconHtml);

  const primary = card?.querySelector(".ws-about-dialog__primary");
  check("the primary button reads Copy version info", primary?.textContent === "Copy version info");
  check("the primary button holds focus on open", window.document.activeElement === primary);
  const pressKey = (key) => {
    const event = new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
    window.document.dispatchEvent(event);
    return event;
  };
  clipboardWrites.length = 0;
  const enter = pressKey("Enter");
  await flush();
  check(
    "Enter copies the version info",
    clipboardWrites.length === 1 && clipboardWrites[0] === "Version: 0.2.0",
  );
  check("Enter's press is consumed so the focused button does not click a second time", enter.defaultPrevented === true);
  check("a copied primary button says so", primary?.textContent === "Copied");

  const closeButton = card?.querySelector(".ws-about-dialog__close");
  closeButton?.focus();
  clipboardWrites.length = 0;
  const enterOnClose = pressKey("Enter");
  await flush();
  check(
    "Enter on another button leaves that button's own action alone",
    clipboardWrites.length === 0 && enterOnClose.defaultPrevented === false,
  );

  pressKey("Escape");
  check("Escape closes the About card", window.document.querySelector(".ws-about-dialog") === null);
  check("closing the About card returns focus to its invoker", window.document.activeElement === invoker);
  about.dispose();

  // A copy confirmation shows only when the write landed: a refused write
  // and a missing clipboard leave the icon and the primary label alone, and
  // the next landed write confirms.
  {
    const refusedAbout = showAboutDialog();
    const refusedCard = window.document.querySelector(".ws-about-dialog");
    const rowCopy = refusedCard?.querySelector('.ws-about-dialog__row[data-field="version"] button');
    const rowIcon = rowCopy?.innerHTML;
    const refusedPrimary = refusedCard?.querySelector(".ws-about-dialog__primary");
    clipboardWrites.length = 0;

    refuseWrites = true;
    rowCopy?.click();
    refusedPrimary?.click();
    await flush();
    check("a refused write leaves the row's copy icon alone", rowCopy?.innerHTML === rowIcon);
    check(
      "a refused write leaves the primary button reading Copy version info",
      refusedPrimary?.textContent === "Copy version info",
    );

    refuseWrites = false;
    fakeNavigator.clipboard = undefined;
    rowCopy?.click();
    refusedPrimary?.click();
    await flush();
    check("a missing clipboard leaves the row's copy icon alone", rowCopy?.innerHTML === rowIcon);
    check(
      "a missing clipboard leaves the primary button reading Copy version info",
      refusedPrimary?.textContent === "Copy version info",
    );

    fakeNavigator.clipboard = {
      writeText: async (text) => {
        clipboardWrites.push(text);
      },
    };
    rowCopy?.click();
    refusedPrimary?.click();
    await flush();
    check("a landed write swaps the row's icon to the check", rowCopy?.innerHTML !== rowIcon);
    check("a landed write labels the primary button Copied", refusedPrimary?.textContent === "Copied");
    check(
      "only the landed writes reached the clipboard",
      clipboardWrites.length === 2 &&
        clipboardWrites[0] === "0.2.0" &&
        clipboardWrites[1] === "Version: 0.2.0",
    );
    refusedAbout.dispose();
  }

  // A build that defines the date gets the date row, its copy button, and
  // the Date line in the primary copy.
  {
    const datedAbout = showDatedAboutDialog();
    const datedCard = window.document.querySelector(".ws-about-dialog");
    const dateRow = datedCard?.querySelector('.ws-about-dialog__row[data-field="date"]');
    check(
      "a build date appears as a labelled row after the version",
      dateRow?.querySelector(".ws-about-dialog__value")?.textContent === "2026-10-08" &&
        dateRow?.previousElementSibling?.getAttribute("data-field") === "version",
    );
    const dateCopy = dateRow?.querySelector("button");
    check("the date row has a labelled copy button", dateCopy?.getAttribute("aria-label") === "Copy date");
    const dateIcon = dateCopy?.innerHTML;
    clipboardWrites.length = 0;
    dateCopy?.click();
    await flush();
    check(
      "the date's copy button copies the date and confirms",
      clipboardWrites.length === 1 && clipboardWrites[0] === "2026-10-08" && dateCopy?.innerHTML !== dateIcon,
    );
    clipboardWrites.length = 0;
    datedCard?.querySelector(".ws-about-dialog__primary")?.click();
    await flush();
    check(
      "the primary copy carries the version and the date",
      clipboardWrites.length === 1 && clipboardWrites[0] === "Version: 0.2.0\nDate: 2026-10-08",
    );
    datedAbout.dispose();
  }

  invoker.remove();
  if (originalNavigator !== undefined) {
    Object.defineProperty(globalThis, "navigator", originalNavigator);
  }
});

if (failures.length > 0) {
  console.error(`about-dialog: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("about-dialog: all assertions passed");
