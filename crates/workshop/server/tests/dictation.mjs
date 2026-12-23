// Run Workshop's TypeScript client and strict event decoder against the
// in-process test server. FFmpeg supplies the PCM blocks of a microphone.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { build } from "esbuild";

const { outputFiles } = await build({
  entryPoints: ["../ui/src/services/realtime-transcription.ts"],
  bundle: true,
  write: false,
  format: "esm",
});
const { RealtimeTranscriptionService } = await import(
  "data:text/javascript;base64," + Buffer.from(outputFiles[0].contents).toString("base64")
);
globalThis.location = new URL(process.argv[2]);
assert.ok(process.env.RUNVIL_WHISPER_AUDIO, "Set RUNVIL_WHISPER_AUDIO to jfk.wav");
const audio = execFileSync("ffmpeg", [
  "-loglevel", "error", "-i", process.env.RUNVIL_WHISPER_AUDIO,
  "-ac", "1", "-ar", "24000", "-f", "s16le", "pipe:1",
]);
const firstPhrase = 2 * 24_000 * 2;
const block = 4_800; // 100 ms
function append(start, end) {
  for (let i = start; i < end; i += block) {
    service.append(Uint8Array.from(audio.subarray(i, Math.min(end, i + block))).buffer);
  }
}
const deadline = setTimeout(() => {
  console.error("Timed out waiting for a local transcript");
  process.exit(1);
}, 240_000);
const service = new RealtimeTranscriptionService();
try {
  const text = await new Promise((resolve, reject) => {
    let streaming = false;
    let committed = false;
    service.onError(({ code }) => {
      if (streaming || code !== "connection_failed") reject(new Error(code));
    });
    service.onState(({ state }) => {
      if (state !== "ready") return;
      streaming = true;
      append(0, firstPhrase);
    });
    service.onEvent(({ event }) => {
      if (event.type === "conversation.item.input_audio_transcription.hypothesis") {
        if (!committed && event.transcript.trim()) {
          console.log("Live caption", event.transcript);
          committed = true;
          append(firstPhrase, audio.length);
          service.commit();
        }
      } else if (event.type === "conversation.item.input_audio_transcription.completed") {
        resolve(event.transcript);
      } else if (event.type === "error" || event.type.endsWith(".failed")) {
        reject(new Error(JSON.stringify(event)));
      }
    });
  });
  console.log(text);
  assert.match(text, /fellow Americans/i);
  assert.match(text, /country/i);
} finally {
  clearTimeout(deadline);
  service.dispose();
}
