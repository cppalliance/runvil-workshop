// Scope: Coordinate push-to-talk gestures across `TakeRegistry`, `SpeechCaptureService`, `RealtimeTranscriptionService`, and `SttInputTarget`.
// Excludes: `take-registry.ts` owns pure take state transitions; `speech-capture.ts` owns microphone audio graphs.

import { Emitter } from "@workshop/platform/event";
import { DisposableStore, toDisposable } from "@workshop/platform/lifecycle";
import { RealtimeTranscriptionService } from "./realtime-transcription";
import type {
  SpeechCaptureService} from "./speech-capture";
import {
  type SpeechCaptureFailure,
  type SpeechCaptureOutcome,
  type SpeechCapturePresence,
} from "./speech-capture";
import type { SttStatus } from "./stt-status";
import type {
  SttBlocker,
  SttElements,
  SttHandle,
  SttMicState,
} from "./stt";
import {
  createTakeRegistry,
  reduceTakeRegistry,
  type TakeRegistryEffect,
  type TakeRegistryInput,
} from "./take-registry";

const BUSY_LABEL = "Dictation is active in another window";
const PREPARATION_FAILED = "Dictation could not start. Press the microphone to retry.";

// One pending gesture per shared microphone. A newer gesture supersedes a
// pending request, but a live recording belongs exclusively to its owner.
const preparations = new WeakMap<SpeechCaptureService, () => void>();

function captureFailureLabel(failure: SpeechCaptureFailure): string {
  if (failure.kind === "permission-denied") {
    return "Microphone permission was denied.";
  }
  if (failure.kind === "device-unavailable") {
    return "No microphone is available.";
  }
  if (failure.kind === "busy") {
    return BUSY_LABEL;
  }
  if (failure.kind === "stop-failed") {
    return "Dictation could not finish capturing audio. Try again.";
  }
  return "Dictation could not start. Try again.";
}

/** Mounts a visually hidden polite live region at the end of the host. */
function mountLiveRegion(host: HTMLElement): HTMLElement {
  const region = host.ownerDocument.createElement("div");
  region.className = "ws-stt-live";
  region.setAttribute("aria-live", "polite");
  region.setAttribute("aria-atomic", "true");
  host.append(region);
  return region;
}

/**
 * Wires push-to-talk to production PCM16 capture and the additive Realtime
 * relay. The registry exclusively owns take state; this layer interprets its
 * typed editor, capture, status, and wire effects, and publishes the mic
 * state the owning part paints. Announcements go to a hidden polite live
 * region mounted on the elements' host, so a screen reader hears finished
 * sentences without leaving the editor. Each instance holds its own owner
 * token for the shared capture service: it streams only audio it owns,
 * and a press while another instance owns the microphone is refused with
 * a reason rather than stealing the take. Its creator's `presence` goes
 * with each start, naming and revealing the surface that holds the
 * microphone.
 */
export function setupStt(
  elements: SttElements,
  status: SttStatus,
  blocked: SttBlocker,
  capture: SpeechCaptureService,
  presence: SpeechCapturePresence,
  providedRealtime?: RealtimeTranscriptionService,
): SttHandle {
  const { input, liveRegionHost } = elements;
  const owner = Symbol("stt-owner");
  const store = new DisposableStore();
  const realtime = providedRealtime ?? store.add(new RealtimeTranscriptionService());
  const liveRegion = liveRegionHost === undefined ? null : mountLiveRegion(liveRegionHost);
  if (liveRegion !== null) {
    store.add(toDisposable(() => liveRegion.remove()));
  }
  let registry = createTakeRegistry();
  if (realtime.state === "ready") {
    registry = reduceTakeRegistry(registry, {
      type: "connection.ready",
      generation: realtime.generation,
    }).state;
  }
  let pendingCaptureStop: Promise<SpeechCaptureOutcome> | null = null;
  let pending: AbortController | null = null;
  let captureGeneration = realtime.generation;
  let disposed = false;

  const stateChange = store.add(new Emitter<SttMicState>());
  let recording = false;
  const ownedElsewhere = (): boolean => capture.owner !== null && capture.owner !== owner;
  let state: SttMicState = ownedElsewhere() ? "blocked" : "idle";

  function publishState(): void {
    const next: SttMicState = recording
      ? "recording"
      : ownedElsewhere()
        ? "blocked"
        : pending !== null ? "preparing" : "idle";
    if (next !== state) {
      state = next;
      stateChange.fire(next);
    }
  }

  function setRecording(on: boolean): void {
    // An idle panel losing its socket must not dim the shared LED.
    if (recording === on) {
      return;
    }
    recording = on;
    status.setRecording(on);
    publishState();
  }

  function releaseCapture(): Promise<SpeechCaptureOutcome> {
    if (pendingCaptureStop !== null) {
      return pendingCaptureStop;
    }
    const stoppingCapture = capture.stop(owner);
    pendingCaptureStop = stoppingCapture;
    void stoppingCapture.finally(() => {
      if (pendingCaptureStop === stoppingCapture) {
        pendingCaptureStop = null;
      }
    });
    return stoppingCapture;
  }

  function interpretEffect(effect: TakeRegistryEffect): void {
    switch (effect.domain) {
      case "editor":
        switch (effect.command) {
          case "replace":
            input.replaceRange(effect.from, effect.to, effect.text, {
              transient: effect.transient,
            });
            return;
          case "restore":
            input.restoreRange?.(effect.from, effect.to, effect.content);
            return;
          case "caret":
            input.setSelection(effect.at, effect.at);
            return;
          case "tentative":
            input.setTentativeRange?.(effect.takeId, effect.range);
            return;
          case "read-only":
            input.setReadOnly(effect.readOnly);
            return;
          case "focus":
            input.focus();
            return;
          default: {
            const exhaustive: never = effect;
            return exhaustive;
          }
        }
      case "capture":
        switch (effect.command) {
          case "clear":
            capture.clear(owner);
            return;
          case "stop": {
            const stoppingCapture = releaseCapture();
            void stoppingCapture.then((outcome) => {
              if (!disposed) {
                dispatch({
                  type: "capture.stopped",
                  generation: effect.generation,
                  takeId: effect.takeId,
                  ok: outcome.ok,
                });
              }
            });
            return;
          }
          default: {
            const exhaustive: never = effect;
            return exhaustive;
          }
        }
      case "status":
        switch (effect.command) {
          case "recording":
            setRecording(effect.recording);
            return;
          case "local":
            status.showLocal(effect.label, effect.severity);
            return;
          case "announce":
            if (liveRegion !== null) {
              liveRegion.textContent = effect.text;
            }
            return;
          default: {
            const exhaustive: never = effect;
            return exhaustive;
          }
        }
      case "wire":
        switch (effect.command) {
          case "append":
            {
              const result = realtime.append(effect.chunk);
            dispatch({
              type: "wire.result",
              generation: result.generation,
              requestId: effect.requestId,
              eventId: result.eventId,
            });
            return;
            }
          case "commit":
            {
              const result = realtime.commit();
            dispatch({
              type: "wire.result",
              generation: result.generation,
              requestId: effect.requestId,
              eventId: result.eventId,
            });
            return;
            }
          case "clear":
            realtime.clear();
            return;
          default: {
            const exhaustive: never = effect;
            return exhaustive;
          }
        }
      default: {
        const exhaustive: never = effect;
        return exhaustive;
      }
    }
  }

  function dispatch(inputEvent: TakeRegistryInput): void {
    const transition = reduceTakeRegistry(registry, inputEvent);
    registry = transition.state;
    for (const effect of transition.effects) {
      interpretEffect(effect);
    }
  }

  store.add(
    realtime.onEvent(({ event, generation }) => {
      if (event.type === "error" && pending !== null && registry.takes.length === 0) {
        preparationFailed();
        return;
      }
      dispatch({ type: "server.event", event, generation });
    }),
  );
  store.add(
    realtime.onState(({ state, generation }) => {
      if (state === "ready") {
        dispatch({ type: "connection.ready", generation });
        if (pending !== null) {
          void startCapture(pending, generation);
        }
      }
    }),
  );
  store.add(
    realtime.onError((error) => {
      if (pending !== null && error.generation === realtime.generation && registry.takes.length === 0) {
        preparationFailed();
        return;
      }
      if (error.scope === "connection") {
        cancelPreparation();
        dispatch({
          type: "connection.lost",
          generation: error.generation,
        });
      } else {
        dispatch({
          type: "service.error",
          generation: error.generation,
          eventId: error.eventId,
        });
      }
    }),
  );
  store.add(
    capture.onAudio((chunk) => {
      // The service's audio event is shared by every surface; only the
      // owner's registry may see the owner's chunks.
      if (capture.owner !== owner) {
        return;
      }
      dispatch({
        type: "capture.audio",
        generation: captureGeneration,
        chunk,
      });
    }),
  );
  store.add(
    capture.onOwnerChange(() => {
      if (ownedElsewhere()) {
        cancelPreparation();
      }
      publishState();
    }),
  );

  function finishPreparation(): void {
    pending = null;
    preparations.delete(capture);
  }

  function cancelPreparation(): void {
    if (pending === null) {
      return;
    }
    const request = pending;
    finishPreparation();
    request.abort();
    // Also close a newly negotiated socket while permission is pending.
    // A reused socket can still owe a previous take its final transcript.
    if (registry.takes.length === 0) {
      realtime.disconnect();
    }
    publishState();
  }

  function preparationFailed(): void {
    cancelPreparation();
    status.showLocal(PREPARATION_FAILED, "error");
  }

  async function startCapture(request: AbortController, generation: number): Promise<void> {
    if (pendingCaptureStop !== null) {
      await pendingCaptureStop;
    }
    if (pending !== request) {
      return;
    }
    const reason = ownedElsewhere() ? BUSY_LABEL : blocked();
    if (reason !== null || realtime.state !== "ready" || generation !== realtime.generation) {
      cancelPreparation();
      if (reason !== null) {
        status.showLocal(reason, "info");
      }
      return;
    }
    captureGeneration = generation;
    const outcome = await capture.start(owner, presence, request.signal);
    if (pending !== request) {
      if (outcome.ok) {
        void releaseCapture();
      }
      return;
    }
    finishPreparation();
    if (!outcome.ok) {
      publishState();
      status.showLocal(captureFailureLabel(outcome), "error");
      return;
    }
    // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- realtime.state may change across await
    if (capture.owner !== owner || realtime.state !== "ready" || generation !== realtime.generation) {
      publishState();
      void releaseCapture();
      return;
    }
    dispatch({
      type: "user.start",
      generation,
      context: input.insertionContext(),
    });
    if (registry.activeTakeId === null || registry.capture !== "recording") {
      publishState();
      void releaseCapture();
    }
  }

  function stop(): void {
    dispatch({ type: "user.stop", generation: realtime.generation });
  }

  function discardIfRecording(): void {
    cancelPreparation();
    dispatch({ type: "user.discard", generation: realtime.generation });
  }

  function press(): void {
    if (disposed) {
      return;
    }
    if (pending !== null) {
      cancelPreparation();
      return;
    }
    if (registry.activeTakeId !== null) {
      stop();
      return;
    }
    const reason = ownedElsewhere() ? BUSY_LABEL : blocked();
    if (reason !== null) {
      status.showLocal(reason, "info");
      return;
    }
    preparations.get(capture)?.();
    pending = new AbortController();
    preparations.set(capture, cancelPreparation);
    publishState();
    if (realtime.state === "ready") {
      void startCapture(pending, realtime.generation);
    } else {
      realtime.connect();
    }
  }

  return {
    press,
    get state(): SttMicState {
      return state;
    },
    onState: stateChange.event,
    discardIfRecording,
    dispose(): void {
      if (disposed) {
        return;
      }
      disposed = true;
      discardIfRecording();
      store.dispose();
    },
  };
}
