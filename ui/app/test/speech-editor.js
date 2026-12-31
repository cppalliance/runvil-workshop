// Launched by workshop-server's speech::editor_tests, outside the UI test glob.
import assert from "node:assert/strict";
import { cp, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { bootWorkbench } from "./helpers/boot.mjs";

const [, , realtimeOrigin, bundle, distDir] = process.argv;
setTimeout(() => {
  console.error("Timed out running the Workshop speech editor test");
  process.exit(1);
}, 30_000).unref();

// The boot helper appends test exports. Keep Cargo's served bundle intact.
await cp(bundle, distDir, { recursive: true });
await writeFile(path.join(distDir, "package.json"), '{"type":"module"}');
const css = await fetch(`${realtimeOrigin}/app.css`);
assert.equal(css.status, 200);
const stylesheet = await css.text();

// First 1.5 s of https://github.com/ggml-org/whisper.cpp/blob/master/samples/jfk.wav
// linearly resampled from 16 to 24 kHz, mono signed PCM16 little-endian.
const pcm = await readFile(new URL("../../../crates/workshop-server/tests/fixtures/jfk-24khz.pcm", import.meta.url));
const halfSecond = 12_000 * 2;
assert.equal(pcm.length, 3 * halfSecond);

async function exercise(ctx) {
  const { agentPanel, document, window, emitAgent, mediaRequests } = ctx;
  const style = document.createElement("style");
  style.textContent = stylesheet;
  document.head.append(style);
  const chat = ctx.agentsSocket();
  if (chat.readyState !== ctx.FakeWebSocket.OPEN) {
    await new Promise((resolve) => chat.addEventListener("open", resolve));
  }
  emitAgent({ type: "agent_session", session: "s1", agent: "chat" });
  emitAgent({
    type: "agent_event",
    index: 0,
    event: { kind: "awaiting_input", section: "chat", turn: 0, content: "" },
  });

  const editor = agentPanel.querySelector(".ws-prompt-input__editor");
  const action = agentPanel.querySelector(".ws-agent-session__action");
  const mark = () => editor.querySelector(".ws-stt-tentative");
  assert.equal(ctx.sttSockets().length, 0);
  assert.equal(action.getAttribute("aria-label"), "Push to talk");
  action.click();
  assert.equal(action.dataset.mic, "preparing");
  assert.equal(mediaRequests.length, 0);
  const [socket] = ctx.sttSockets();
  assert.ok(socket instanceof window.WebSocket);
  const events = [];
  socket.addEventListener("message", ({ data }) => events.push(JSON.parse(data)));
  async function until(label, ready) {
    const deadline = Date.now() + 5_000;
    while (!ready()) {
      if (Date.now() >= deadline) {
        assert.fail(`Waiting for ${label}: ${ctx.statusText.textContent}, ${JSON.stringify(events)}`);
      }
      await new Promise((resolve) => window.requestAnimationFrame(resolve));
    }
  }
  await until("capture", () => action.dataset.mic === "recording");
  assert.deepEqual(events.map((event) => event.type), ["session.created", "session.updated"]);
  assert.equal(mediaRequests.length, 1);
  assert.equal(editor.getAttribute("contenteditable"), "false");

  // Each snapshot replaces the previous one. Agreed words lose the mark;
  // the editor holds back the last tentative word until more audio arrives.
  const revisions = [
    ["And sew", "And sew"],
    ["And so I", " so I"],
    ["And so my fellow", " my fellow"],
  ];
  for (const [i, [shown, tentative]] of revisions.entries()) {
    ctx.emitPcm(Uint8Array.from(pcm.subarray(i * halfSecond, (i + 1) * halfSecond)).buffer);
    await until(`hypothesis ${i + 1}`, () => events.some((event) =>
      event.type === "conversation.item.input_audio_transcription.hypothesis" && event.revision === i + 1,
    ));
    assert.equal(editor.textContent, shown);
    assert.equal(mark()?.textContent, tentative);
    assert.equal(window.getComputedStyle(mark()).opacity, "0.5");
  }

  action.click();
  await until("completion", () => events.some(
    (event) => event.type === "conversation.item.input_audio_transcription.completed",
  ));
  const final = "And so, my fellow Americans.";
  assert.equal(editor.getAttribute("contenteditable"), "true");
  assert.equal(editor.textContent, final);
  assert.equal(mark(), null);
  assert.ok(editor.editor.commands.undo());
  assert.equal(editor.textContent, "");
  assert.ok(editor.editor.commands.redo());
  assert.equal(editor.textContent, final);
  assert.equal(action.getAttribute("aria-label"), "Send");
  const before = chat.sent.length;
  action.click();
  assert.deepEqual(chat.sent.slice(before).map((data) => JSON.parse(data)), [
    { type: "input_response", text: final },
  ]);
  assert.equal(editor.textContent, "");
  const closed = new Promise((resolve, reject) => {
    socket.addEventListener("close", resolve, { once: true });
    socket.addEventListener("error", () => reject(new Error("dictation socket failed while closing")), { once: true });
  });
  socket.close();
  assert.equal((await closed).wasClean, true, "server acknowledged the close frame");
}

await bootWorkbench("recorded speech to chat", exercise, { realtimeOrigin, distDir });
