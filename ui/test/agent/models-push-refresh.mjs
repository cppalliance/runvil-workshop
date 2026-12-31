// Models frames: a pushed catalog refreshes the model service without a fetch and without
// touching the selection, which the server owns. The selection moves only
// when a workbench snapshot says so: a catalog push that drops the
// selected model changes nothing locally until the server's snapshot
// lands with the reconciled selection. Both sides are asserted observably
// through the agent toolbar's model picker: after a push its dropdown
// lists the pushed models, and the trigger label follows the workbench
// snapshots alone.
// Run: node --test test/agent/models-push-refresh.mjs (after `npm run build`).
import { bootWorkbench } from "../helpers/boot.mjs";

await bootWorkbench("models push refreshes the picker's catalog, snapshots move the selection", async ({ document, emitModels, emitWorkbench, failures, wsSocket }) => {
  const trigger = document.querySelector("#dock .ws-agent-panel .ws-model-picker-trigger");
  if (!trigger) {
    failures.push("the agent toolbar's model picker trigger did not mount");
    return;
  }
  const label = () => trigger.querySelector(".ws-model-picker-trigger__label")?.textContent ?? "";
  // Opens the picker's dropdown, reads the row labels, toggles it closed.
  const pickerRows = () => {
    trigger.click();
    const rows = [...document.querySelectorAll(".menu-popup .menu-item__label")].map(
      (el) => el.textContent ?? "",
    );
    trigger.click();
    return rows;
  };

  if (label() !== "test-model") {
    failures.push(`the boot snapshot's selection did not reach the picker: "${label()}"`);
  }

  // The push must observably reach the picker - the socket's onModels feed
  // into the model service: open the dropdown and read its rows off the
  // catalog, while the label keeps the server-owned selection.
  emitModels([
    { id: "fresh-model", description: "pushed" },
    { id: "test-model", description: "scripted" },
  ]);
  let rows = pickerRows();
  if (!rows.includes("fresh-model") || !rows.includes("test-model")) {
    failures.push(`the pushed catalog did not render as picker rows: ${rows.join(",")}`);
  }
  if (label() !== "test-model") {
    failures.push(`a catalog push moved the server-owned selection: "${label()}"`);
  }

  emitModels([{ id: "fresh-model", description: "pushed" }]);
  rows = pickerRows();
  if (!rows.includes("fresh-model") || rows.includes("test-model")) {
    failures.push(`a narrowing catalog push did not replace the picker rows: ${rows.join(",")}`);
  }
  if (label() !== "test-model") {
    failures.push(`a catalog push that dropped the selection changed it locally: "${label()}"`);
  }

  emitWorkbench({ selected: "fresh-model" });
  if (label() !== "fresh-model") {
    failures.push(`the workbench snapshot's selection did not take effect: "${label()}"`);
  }

  emitModels([]);
  emitWorkbench({ selected: null, chat_ready: false });
  const setup = document.querySelector("#dock .ws-model-setup");
  const refresh = setup?.querySelector("button");
  if (!refresh || setup.hidden || !setup.textContent.includes("runvil login")) {
    failures.push("empty discovery must offer runvil login guidance and Refresh models");
    return;
  }
  const socket = wsSocket();
  const start = socket.sent.length;
  refresh.click();
  if (!refresh.disabled || socket.sent.at(-1) !== JSON.stringify({ type: "refresh_models" })) {
    failures.push("the empty picker did not request refresh over /ws");
  }
  const message = "Discovery failed. Check runvil login.";
  socket.onmessage({ data: JSON.stringify({ type: "error", message }) });
  if (refresh.disabled || document.querySelector(".toast-error .toast__message")?.textContent !== message) {
    failures.push("a refused refresh must explain the failure and permit a retry");
  }
  trigger.click();
  document.querySelector(".ws-model-menu .menu-item")?.click();
  emitModels([{ id: "local/chat" }, { id: "provider/chat" }]);
  emitWorkbench({ selected: "local/chat" });
  if (!setup.hidden || label() !== "local/chat") {
    failures.push("discovery recovery did not hide setup and show the server's default");
  }
  trigger.click();
  document.querySelectorAll(".ws-model-menu .menu-item")[1]?.click();
  const requests = socket.sent.slice(start).map((raw) => JSON.parse(raw));
  const expected = [
    { type: "refresh_models" },
    { type: "refresh_models" },
    { type: "select_model", model: "provider/chat" },
  ];
  if (JSON.stringify(requests) !== JSON.stringify(expected) || label() !== "local/chat") {
    failures.push("refresh and selection must send only the requested commands, with full model ids");
  }
  emitWorkbench({ selected: "provider/chat" });
  if (label() !== "provider/chat") failures.push("the selected endpoint/model did not reach the picker");
});
