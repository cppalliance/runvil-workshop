// The agent-session view: paints the service's transcript into the feed
// and maps the agent's state onto the chat input. The transcript is
// built the way Cursor draws it: buildTranscript turns the service's items
// into turns of keyed rows plus a tail status, and the TranscriptView
// reconciles them by key, so a streaming delta updates its row in place
// and an opened thought or group stays as the operator left it. Every
// content string is untrusted model-, tool-, or user-authored data:
// reply and thinking markdown renders through renderMarkdown, whose
// DOMPurify pass is the last step before the DOM; user text, tool
// arguments, and tool output land through textContent.
//
// Errors don't take rows. An error opens the composer's error popup
// (title, message, and Try again). A failed open retries the session;
// a turn error retries the last message while the chat accepts input.
//
// The composer stays editable. Send answers a waiting agent or steers a
// running turn. Stop cancels that turn. The status bar explains a blocked
// send when the operator needs to pick a model.

import "./agent-session.css";

import { Disposable, toDisposable } from "@workshop/platform/lifecycle";
import type { AgentSessionService } from "../../services/agent-session";
import type { ModelService } from "../../services/model-service";
import { getServiceOrNull } from "@workshop/platform/service-registry";
import type { StatusBar } from "@workshop/platform/status-bar";
/* Dictation port.
import {
  SpeechCaptureService,
  type SpeechCapturePresence,
} from "../../services/speech-capture";
import type { SttStatus } from "../../services/stt-status";
import { openInZone } from "../layout/zones";
import { setupStt, type SttHandle } from "../stt/stt";
*/
import { TOAST_STACK } from "../../services/toast-service";
import { TEXT_CONTROL_SERVICE } from "@workshop/platform/text-control-service";
import { AgentToolbar } from "./agent-toolbar";
import { buildTranscript } from "./transcript/transcript-model";
import { openPathAtLine } from "../workspace/file-actions";
import { TranscriptView } from "./transcript/transcript-view";
import { ChatBox } from "../chatbox/chat-box";
import type { ChatBoxError, ChatBoxEvent, ChatBoxProps } from "../chatbox/types";

const SESSION_LABEL = "Chat session";

/** The toast a turn's Copy raises. */
const COPIED_TOAST = "Message copied to clipboard";

/* Dictation port: the panel capture names and reveals.
export interface AgentSessionHost {
  // The panel's `instance` param; undefined for the boot-time singleton.
  readonly instance: string | undefined;
  // The panel's current tab title, read on every call.
  title(): string | undefined;
}
*/

/** The error the popup shows: what the service folded, as the box takes it. */
interface PopupError {
  readonly title: string | null;
  readonly message: string;
}

/**
 * The session surface: the transcript feed over the chat box. The
 * toolbar (mode chip, model picker, context ring) mounts into the box's
 * controls slot only when the composition root threads a ModelService
 * through; a view built without one mounts none. The box is always
 * editable; send stays disabled until the agent first waits or works and
 * again once its run ends, and a configured model service marks the send
 * action blocked until its selected model is available. A send hands
 * the operator's message to the service, clears the box on success, and
 * pins the feed to the bottom.
 */
export class AgentSessionView extends Disposable {
  readonly element: HTMLElement;
  /**
   * The chat box under the feed. Exposed so tests can drive content and
   * selection - the DOM alone sets neither on a ProseMirror editor.
   */
  readonly chatBox: ChatBox;
  /** The transcript feed; its `element` is the scrolling region. */
  readonly transcript: TranscriptView;
  // private readonly stt: SttHandle;
  private readonly toolbar: AgentToolbar | null = null;
  private popup: PopupError | null = null;
  private sessionRetry: (() => void) | null = null;
  private sessionRun = 0;

  constructor(
    private readonly service: AgentSessionService,
    // private readonly status: SttStatus,
    private readonly status: Pick<StatusBar, "showLocal">,
    private readonly modelService?: ModelService,
    // speechCapture?: SpeechCaptureService,
    // host?: AgentSessionHost,
  ) {
    super();
    this.sessionRun = service.run;
    this.element = document.createElement("section");
    this.element.className = "ws-agent-session";
    this.element.setAttribute("aria-label", SESSION_LABEL);

    this.transcript = this._register(
      new TranscriptView({
        copied: () => {
          getServiceOrNull(TOAST_STACK)?.show(COPIED_TOAST, "info");
        },
        openFile: (path, line) => {
          openPathAtLine(path, line);
        },
      }),
    );

    // The box is composed from what this view resolves: the toolbar for
    // its controls slot and the text-control registrar; the box itself
    // touches no registry.
    const boxProps: {
      -readonly [K in keyof ChatBoxProps]: ChatBoxProps[K];
    } = {
      placeholder: "Plan, Build, / for skills, @ for context",
      ariaLabel: "Message",
      // mic: "idle",
    };
    if (modelService !== undefined) {
      this.toolbar = this._register(new AgentToolbar(modelService));
      boxProps.controls = this.toolbar.element;
      boxProps.mode = this.toolbar.mode;
    }
    const textControls = getServiceOrNull(TEXT_CONTROL_SERVICE);
    if (textControls !== null) {
      boxProps.textControls = textControls.register.bind(textControls);
    }
    const chatBox = new ChatBox(boxProps, (event) => this.onChatBoxEvent(event));
    const outer = document.createElement("div");
    outer.className = "ws-agent-session__outer";
    outer.appendChild(chatBox.element);
    if (this.toolbar !== null) {
      outer.appendChild(this.toolbar.modelSetup);
    }
    this.element.append(this.transcript.element, outer);

    // Element-owned listeners die with the elements; only service
    // subscriptions need the lifecycle.
    this._register(this.service.onDidChangeTranscript(() => this.renderFeed()));
    this._register(
      this.service.onDidChangeGenerating(() => {
        this.renderFeed();
        // Stop follows `generating`: it shows from a send until the agent
        // waits, the run ends, an error lands, or a cancel goes out, and
        // again while a round newer than the cancel streams.
        this.renderInputState();
      }),
    );
    this._register(this.service.onDidChangeReconnecting(() => this.renderFeed()));
    if (this.toolbar !== null) {
      this._register(
        this.toolbar.onDidChangeMode((mode) => {
          this.chatBox.update({ mode });
        }),
      );
    }
    // Shift+Tab inside the composer opens the mode menu, and pressing it
    // again cycles. It cannot be a registered keybinding: a claimed chord is
    // swallowed everywhere, and Shift+Tab is every other control's way back.
    this.element.addEventListener("keydown", this.onKeydown);
    this._register(toDisposable(() => this.element.removeEventListener("keydown", this.onKeydown)));
    this._register(this.service.onError(() => this.showError()));
    this._register(
      this.service.onDidChangeSession(() => {
        // A new session replays from index zero. Clear the previous error.
        if (this.sessionRun !== this.service.run) {
          // const replaced = this.sessionRun > 0;
          this.sessionRun = this.service.run;
          this.clearError();
          // if (replaced) {
          //   this.stt.discardIfRecording();
          // }
        }
      }),
    );
    this._register(this.service.onDidChangeStarted(() => this.renderInputState()));
    if (this.modelService !== undefined) {
      this._register(this.modelService.onDidChangeCurrent(() => this.renderInputState()));
      this._register(this.modelService.onDidChangeModels(() => this.renderInputState()));
    }

    /* Dictation port: setup opens a Realtime socket even before a press.
    // The dictation control over the box. Registered before the box so
    // disposal discards a live take while the editor still stands.
    // Production injects the composition root's capture service; isolated
    // views own a fallback for tests and previews.
    const capture = speechCapture ?? new SpeechCaptureService();
    const presence: SpeechCapturePresence = {
      label: () => {
        const title = host?.title() ?? SESSION_LABEL;
        const agent = this.service.session?.agent;
        return agent === undefined ? title : `${title} (${agent})`;
      },
      reveal: () => {
        const instance = host?.instance;
        openInZone("agent", instance === undefined ? {} : { instance });
      },
    };
    this.stt = this._register(
      setupStt({ input: chatBox, liveRegionHost: this.element }, status, () => null, capture, presence),
    );
    if (speechCapture === undefined) {
      this._register(capture);
    }
    // Dictation's state is the box's mic prop: seeded once the handle
    // exists (the box had to come first, the handle needs it as its
    // target), then driven by every change.
    chatBox.update({ mic: this.stt.state });
    this._register(this.stt.onState((state) => chatBox.update({ mic: state })));
    */
    this.chatBox = this._register(chatBox);

    this.renderFeed();
    this.renderInputState();
  }

  private onChatBoxEvent(event: ChatBoxEvent): void {
    switch (event.type) {
      case "send":
        this.submit();
        return;
      // case "mic-press":
      //   this.stt.press();
      //   return;
      case "retry":
        this.retry();
        return;
      case "stop":
        this.cancelTurn();
        return;
      case "command":
      case "cancel":
      // case "mic-release":
        // Not produced by the box in this configuration; reserved.
        return;
      default: {
        const exhaustive: never = event;
        return exhaustive;
      }
    }
  }

  /**
   * Repaints the transcript from the service: the model is rebuilt from
   * the items and the transcript view reconciles it by key, so only the
   * rows that changed repaint.
   */
  private renderFeed(): void {
    const generating = this.service.generating;
    this.transcript.render(
      buildTranscript(this.service.items, generating, this.service.reconnecting),
      generating,
    );
  }

  /**
   * Maps the agent's state onto the box: always editable, the send action
   * idle until the agent first waits or works and again once its run
   * ends, since its run takes no message then, and blocked (still
   * clickable, so the press can say why) while a configured model service
   * has no selection. While the agent generates the action is Stop, which
   * the box shows over an empty box and turns into send for a follow-up
   * once the box holds text.
   */
  private renderInputState(): void {
    const generating = this.service.generating;
    this.chatBox.update({
      editable: true,
      action: generating
        ? "stop"
        : this.service.started
          ? this.modelService?.chatReady !== false
            ? "send"
            : "send-blocked"
          : "idle",
    });
    this.renderError();
  }

  // --- The composer's commands -----------------------------------------------------------

  /**
   * Stop (the round button, Ctrl+Shift+Backspace): cancels the running
   * turn. Answers false when no turn is running or the socket is down, so
   * a chord with nothing to stop is a no-op.
   */
  cancelTurn(): boolean {
    if (!this.service.generating) {
      return false;
    }
    return this.service.cancelTurn();
  }

  /** Focuses the composer's editor. */
  focusInput(): void {
    this.chatBox.focus();
  }

  /*
   * Voice Input (Ctrl+Shift+Space): the mic's press from the keyboard. The
   * round button is the mic only over an empty box, so a take that starts
   * or ends with text already in the box goes through here.
  toggleVoiceInput(): void {
    this.stt.press();
  }
  */

  /** Whether focus sits inside this view, composer or transcript. */
  hasFocus(): boolean {
    return this.element.contains(this.element.ownerDocument.activeElement);
  }

  /** Whether the session has no turn yet and the composer holds no draft: a chat to reuse. */
  isEmpty(): boolean {
    return this.service.items.length === 0 && this.chatBox.getText() === "";
  }

  /** Opens the mode menu, or cycles to the next mode while it is open. */
  openModeMenu(): void {
    this.toolbar?.openModeMenu();
  }

  /** Opens the model menu. */
  openModelMenu(): void {
    this.toolbar?.openModelMenu();
  }

  /** Shift+Tab with focus in the composer: the mode menu. */
  private readonly onKeydown = (event: KeyboardEvent): void => {
    if (event.key !== "Tab" || !event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) {
      return;
    }
    const target = event.target;
    if (!(target instanceof Element) || target.closest(".ws-prompt-input") === null) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    this.openModeMenu();
  };

  // --- The error popup ---------------------------------------------------------------

  /** Opens the popup with the error the service just folded. */
  private showError(): void {
    const last = this.service.items[this.service.items.length - 1];
    if (last?.kind !== "error") {
      return;
    }
    this.popup = { title: last.title, message: last.message };
    this.renderError();
  }

  private clearError(): void {
    this.popup = null;
    this.sessionRetry = null;
    this.renderError();
  }

  /** Retrying a failed connection must not reissue the user's last turn. */
  setSessionRetry(retry: (() => void) | null): void {
    this.sessionRetry = retry;
    this.renderError();
  }

  /** The text of the last user message, or null before the operator has sent one. */
  private lastUserText(): string | null {
    const items = this.service.items;
    for (let index = items.length - 1; index >= 0; index--) {
      const item = items[index];
      if (item?.kind === "user") {
        return item.text;
      }
    }
    return null;
  }

  private renderError(): void {
    if (this.popup === null) {
      this.chatBox.update({ error: null });
      return;
    }
    const error: { -readonly [K in keyof ChatBoxError]: ChatBoxError[K] } = {
      message: this.popup.message,
    };
    if (this.popup.title !== null) {
      error.title = this.popup.title;
    }
    if (this.sessionRetry !== null) {
      error.tryAgain = "enabled";
    } else if (this.lastUserText() !== null) {
      error.tryAgain =
        this.service.started && this.modelService?.chatReady !== false ? "enabled" : "disabled";
    }
    this.chatBox.update({ error });
  }

  private retry(): void {
    if (this.sessionRetry !== null) {
      this.focusInput();
      this.sessionRetry();
      return;
    }
    const text = this.lastUserText();
    if (text === null || !this.service.started || this.modelService?.chatReady === false) {
      return;
    }
    // this.stt.discardIfRecording();
    if (this.service.respond(text)) {
      this.transcript.forcePin();
      this.clearError();
    }
  }

  /**
   * Sends the box's text as the operator's message, byte-exact - never
   * trimmed, because the wire contract is what the operator typed. It
   * answers the waiting agent or steers the turn the agent works on; the
   * box offers send only once the agent has started. An empty box sends
   * nothing; a failed send keeps the text for the retry.
   */
  private submit(): void {
    const text = this.chatBox.getText();
    if (text === "") {
      return;
    }
    if (this.modelService?.chatReady === false) {
      this.status.showLocal(
        this.modelService.models.length === 0
          ? "Run runvil login in a terminal, then choose Refresh models."
          : this.modelService.hasSelectedModel
            ? "The selected model is not ready yet."
            : "Select a model before sending.",
        "info",
      );
      return;
    }
    // Dictation port: read before discarding, which restores the pre-take text.
    // this.stt.discardIfRecording();
    if (this.service.respond(text)) {
      this.chatBox.clear();
      this.transcript.forcePin();
      this.clearError();
    }
  }
}
