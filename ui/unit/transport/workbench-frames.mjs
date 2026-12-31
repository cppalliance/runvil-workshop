// Workbench frame and event sends for WorkshopSocket: a pushed
// workbench frame routes to the onWorkbench emitter; workbench pushes that
// arrive before ready() replay through the boot queue in arrival order
// beside status and models pushes; selectModel and refreshModels put the
// documented event frames on the wire and return true; when the socket is
// down they send nothing and return false, so the caller can surface the
// failure. Drives the socket against a scripted fake WebSocket, no DOM
// needed.
// Run: node --test unit/transport/workbench-frames.mjs
import { writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as esbuild from "esbuild";
import { assertNoLeaks } from "../../test/helpers/leak-check.mjs";

const uiDir = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");

const bundle = await esbuild.build({
  stdin: {
    contents: `
      export * as lifecycle from "@workshop/platform/lifecycle";
      export { WorkshopSocket } from "./src/transport/workshop-socket.ts";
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
});

const bundlePath = path.join(os.tmpdir(), "runvil-workbench-frames-test.mjs");
await writeFile(bundlePath, bundle.outputFiles[0].text);
const { lifecycle, WorkshopSocket } = await import(pathToFileURL(bundlePath).href);

const failures = [];
function check(name, condition) {
  if (!condition) failures.push(name);
}

const fakeSockets = [];
class FakeWebSocket {
  static OPEN = 1;
  readyState = 0;
  sent = [];
  onopen = null;
  onclose = null;
  onerror = null;
  onmessage = null;
  constructor(url) {
    this.url = url;
    fakeSockets.push(this);
  }
  send(data) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
  }
  // Test-side controls, not part of the WebSocket surface.
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  message(frame) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
  drop() {
    this.readyState = 3;
    this.onclose?.();
  }
}
globalThis.WebSocket = FakeWebSocket;

function workbenchFrame(overrides = {}) {
  return {
    type: "workbench",
    selected: "local/gpt-test",
    chat_ready: true,
    ...overrides,
  };
}

function statusFrame(label) {
  return {
    type: "status",
    label,
    description: "",
    severity: "info",
    activity: "general",
    busy: false,
  };
}

await assertNoLeaks(lifecycle, async () => {
  // --- A workbench push routes to the onWorkbench emitter -------------------

  const socket = new WorkshopSocket("ws://fake/ws");
  const snapshots = [];
  socket.onWorkbench((frame) => snapshots.push(frame));
  socket.ready();
  socket.connect();
  fakeSockets[0].open();
  fakeSockets[0].message(workbenchFrame());
  check("a workbench push reaches the onWorkbench emitter", snapshots.length === 1);
  check(
    "the emitted frame holds the full model slug and readiness",
    snapshots[0]?.selected === "local/gpt-test" && snapshots[0]?.chat_ready === true,
  );
  fakeSockets[0].message(workbenchFrame({ selected: null, chat_ready: false }));
  check(
    "the empty model state reaches the same subscription",
    snapshots.length === 2 && snapshots[1]?.selected === null && !snapshots[1]?.chat_ready,
  );

  // --- Send methods put the documented event frames on the wire -------------

  check("refreshModels reports success", socket.refreshModels() === true);
  check(
    "refreshModels requests discovery without any provider configuration",
    fakeSockets[0].sent.at(-1) === JSON.stringify({ type: "refresh_models" }),
  );
  check("selectModel on an open socket reports success", socket.selectModel("local/gpt-test") === true);
  check(
    "selectModel keeps the endpoint/model slug intact",
    fakeSockets[0].sent.at(-1) === JSON.stringify({ type: "select_model", model: "local/gpt-test" }),
  );

  // --- Socket down: the send methods fail loudly instead of dropping --------

  const sentBeforeDrop = fakeSockets[0].sent.length;
  fakeSockets[0].drop();
  check("refreshModels on a downed socket reports failure", socket.refreshModels() === false);
  check("selectModel on a downed socket reports failure", socket.selectModel("gpt-test") === false);
  check(
    "a downed socket sends nothing",
    fakeSockets[0].sent.length === sentBeforeDrop,
  );
  socket.dispose();

  // --- Workbench pushes replay through the boot queue ------------------------

  const bootSocket = new WorkshopSocket("ws://fake/ws");
  const replayed = [];
  bootSocket.onStatus((frame) => replayed.push(`status:${frame.label}`));
  bootSocket.onError((frame) => replayed.push(`error:${frame.message}`));
  bootSocket.onWorkbench((frame) => replayed.push(`workbench:${frame.selected}`));
  bootSocket.connect();
  const bootWire = fakeSockets.at(-1);
  bootWire.open();
  bootWire.message(statusFrame("s1"));
  bootWire.message({ type: "error", message: "Use runvil login" });
  bootWire.message(workbenchFrame({ selected: null, chat_ready: false }));
  bootWire.message(workbenchFrame({ selected: "studio/chat" }));
  check("no workbench push is delivered before ready()", replayed.length === 0);
  bootSocket.ready();
  check(
    "ready() replays id-less startup errors in order with status and workbench snapshots",
    replayed.join(",") === "status:s1,error:Use runvil login,workbench:null,workbench:studio/chat",
  );
  bootWire.message(workbenchFrame({ selected: "local/chat" }));
  check(
    "a workbench push after ready() delivers immediately",
    replayed.length === 5 && replayed.at(-1) === "workbench:local/chat",
  );
  bootSocket.dispose();

  // --- A socket that never opened also fails the send methods ---------------

  const closedSocket = new WorkshopSocket("ws://fake/ws");
  check(
    "selectModel before any connection reports failure",
    closedSocket.selectModel("gpt-test") === false,
  );
  check(
    "refreshModels before any connection reports failure",
    closedSocket.refreshModels() === false,
  );
  closedSocket.dispose();
});

if (failures.length > 0) {
  console.error(`workbench-frames: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("workbench-frames: all assertions passed");
process.exit(0);
