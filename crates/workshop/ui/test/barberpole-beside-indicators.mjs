// The activity LED stays visible beside the barberpole, even on busy frames.
// Run: node test/barberpole-beside-indicators.mjs (after `npm run build`).
import { bootWorkbench } from "./helpers/boot.mjs";

await bootWorkbench("the barberpole shows beside the activity LED", async (ctx) => {
  const { emitStatus, barberpoleEl, indicatorsEl, ledEl, failures } = ctx;
  if (!indicatorsEl) {
    failures.push("status bar indicators group missing");
    return;
  }
  if (!barberpoleEl) {
    failures.push("status bar barberpole missing");
    return;
  }
  if (indicatorsEl.hidden) {
    failures.push("the indicators group must start visible");
  }
  if (!barberpoleEl.hidden) {
    failures.push("the barberpole must start hidden");
  }
  const following = barberpoleEl.compareDocumentPosition(indicatorsEl);
  if ((following & barberpoleEl.DOCUMENT_POSITION_FOLLOWING) === 0) {
    failures.push("the barberpole does not precede the indicators group in DOM order");
  }
  if (barberpoleEl.nextElementSibling?.firstElementChild !== indicatorsEl) {
    failures.push("something sits between the barberpole and the indicators group");
  }
  const reading = [...indicatorsEl.children].map((el) => el.dataset.indicator).join(",");
  // Dictation port: the original order was "mic-meter,recording,activity".
  if (reading !== "activity") {
    failures.push(`expected only the activity indicator, got ${reading}`);
  }

  emitStatus({
    label: "Downloading model",
    description: "1 of 2",
    activity: "general",
    busy: true,
  });
  if (barberpoleEl.hidden) {
    failures.push("a busy frame did not reveal the barberpole");
  }
  if (indicatorsEl.hidden) {
    failures.push("a busy frame hid the indicators group");
  }
  if (ledEl.hidden) {
    failures.push("a busy frame hid the activity LED");
  }

  emitStatus({ label: "Download complete", description: "ready" });
  if (!barberpoleEl.hidden) {
    failures.push("a non-busy frame did not hide the barberpole");
  }
  if (indicatorsEl.hidden) {
    failures.push("a non-busy frame hid the indicators group");
  }
});
