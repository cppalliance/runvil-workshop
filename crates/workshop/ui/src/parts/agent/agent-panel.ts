// The agent-session surface as a Dockview panel: one socket and one
// panel, holding one session at a time: the last chat tab's own delete
// starts the next session on the same socket. The panel composes the wire
// (AgentSocket), the state (AgentSessionService), and the session view.

import type { GroupPanelPartInitParameters } from "dockview";
import { getServiceOrNull } from "@workshop/platform/service-registry";
import type { StatusBar } from "@workshop/platform/status-bar";
import { WorkshopPart } from "@workshop/platform/workshop-part";
import { AgentSessionService } from "../../services/agent-session";
import { AgentSocket } from "../../services/agent-socket";
import type { ModelService } from "../../services/model-service";
import type { ResumableConversation } from "../../services/protocol";
// import type { SpeechCaptureService } from "../../services/speech-capture";
// import type { SttStatus } from "../../services/stt-status";
import { TOAST_STACK } from "../../services/toast-service";
import type { AgentPanelHandle } from "./agent-handle";
import { AgentSessionView } from "./agent-session-view";

// Standalone panels can run without the status bar.
// const SILENT_STATUS: SttStatus = {
const SILENT_STATUS: Pick<StatusBar, "showLocal"> = {
  showLocal: () => undefined,
  // setRecording: () => undefined,
};

export type CloseDuplicateChat = (session: string, except: AgentPanelHandle) => boolean;

export interface OpenChats {
  show(session: string, except: AgentPanelHandle | null): void;
  remove(session: string, except: AgentPanelHandle | null): boolean;
  closeIfOthers(except: AgentPanelHandle): boolean;
}

const NO_OTHER_TAB: CloseDuplicateChat = () => false;

const NO_OPEN_CHATS: OpenChats = {
  show: () => undefined,
  remove: () => false,
  closeIfOthers: () => false,
};

type Intent =
  | { readonly kind: "launch" }
  | { readonly kind: "failed"; readonly session?: string }
  | { readonly kind: "resume"; readonly session: string };

const LIST_WAIT_MS = 2000;

export class AgentPanel extends WorkshopPart implements AgentPanelHandle {
  private instance: string | undefined;
  private intent: Intent | null = { kind: "launch" };
  private service: AgentSessionService | null = null;
  private view: AgentSessionView | null = null;
  private deleting: { readonly session: string; readonly connection: number } | null = null;
  private released = false;
  private resumed = false;
  private readonly discarding = new Map<string, number>();
  private readonly chatListeners = new Set<(chats: readonly ResumableConversation[]) => void>();
  private readonly pendingLists = new Set<() => void>();
  private disposed = false;
  private opened: { readonly intent: Intent; readonly connection: number } | null = null;
  // A focus asked for before the view exists lands as soon as it does.
  private focusWhenBuilt = false;

  constructor(
    // private readonly status: SttStatus = SILENT_STATUS,
    private readonly status: Pick<StatusBar, "showLocal"> = SILENT_STATUS,
    private readonly modelService?: ModelService,
    // private readonly speechCapture?: SpeechCaptureService,
    private readonly closeDuplicateChat: CloseDuplicateChat = NO_OTHER_TAB,
    private readonly openChats: OpenChats = NO_OPEN_CHATS,
  ) {
    super();
    this.element.className = "ws-agent-panel";
  }

  override init(parameters: GroupPanelPartInitParameters): void {
    const instance = parameters.params?.instance;
    this.instance = typeof instance === "string" ? instance : undefined;
    const session = parameters.params?.session;
    if (typeof session === "string") {
      this.intent = { kind: "resume", session };
    }
    super.init(parameters);
  }

  protected create(parent: HTMLElement): void {
    const socket = new AgentSocket();
    const service = new AgentSessionService(socket);
    this._register(socket);
    this._register(service);
    this.service = service;
    const view = this._register(
      /* Dictation port: capture presence names and reveals this tab.
      new AgentSessionView(service, this.status, this.modelService, this.speechCapture, {
        instance: this.instance,
        title: () => this.panelApi?.title,
      }),
      */
      new AgentSessionView(service, this.status, this.modelService),
    );
    this.view = view;
    parent.appendChild(view.element);
    this._register(
      service.onDidChangeSession((frame) => {
        if (
          frame.session === this.deleting?.session &&
          service.connection > this.deleting.connection
        ) {
          this.deleting = null;
        }
        if (this.intent !== null) {
          this.resumed = this.intent.kind === "resume";
        }
        this.intent = null;
        this.released = false;
        this.panelApi?.updateParameters({
          instance: this.instance,
          session: frame.session,
        });
        this.notifyChats(service.resumable);
      }),
    );
    this._register(
      service.onError(() => {
        if (this.intent?.kind === "launch") {
          this.failed();
        } else if (this.intent?.kind === "resume" && service.session === null) {
          this.failed(this.intent.session);
        }
      }),
    );
    const release = (): void => {
      this.released = true;
      this.resumed = false;
      this.failed(service.session?.session);
      this.notifyChats(service.resumable);
    };
    this._register(
      service.onReattachRefused(() => {
        if (
          this.deleting !== null &&
          service.connection > this.deleting.connection &&
          !service.resumable.some((listed) => listed.session === this.deleting?.session)
        ) {
          this.deleted(service);
          return;
        }
        release();
      }),
    );
    this._register({
      dispose: () => {
        this.disposed = true;
        this.chatListeners.clear();
        for (const cancel of [...this.pendingLists]) {
          cancel();
        }
        this.pendingLists.clear();
      },
    });
    this._register(
      service.onDiscarded((session) => {
        if (!service.resumable.some((listed) => listed.session === session)) {
          this.discarding.delete(session);
        }
        if (session === this.deleting?.session) {
          this.deleted(service);
        }
      }),
    );
    this._register(
      service.onDiscardRefused(({ session, message, released }) => {
        const wasDiscarding = this.discarding.delete(session);
        const wasDeleting = session === this.deleting?.session;
        if (wasDeleting) {
          this.deleting = null;
          this.updateRetry();
        }
        const own =
          wasDeleting ||
          session === this.sessionId() ||
          (this.released && session === this.lastSession());
        if (released && own) {
          release();
          if (this.panelApi?.isVisible !== true) {
            getServiceOrNull(TOAST_STACK)?.show(message, "error");
          }
          return;
        }
        if (wasDiscarding) {
          this.notifyChats(service.resumable);
        }
        getServiceOrNull(TOAST_STACK)?.show(message, "error");
      }),
    );
    this._register(
      service.onDidChangeResumable((resumable) => {
        for (const [session, connection] of this.discarding) {
          if (
            service.connection > connection ||
            !resumable.some((listed) => listed.session === session)
          ) {
            this.discarding.delete(session);
          }
        }
        if (this.deleting !== null && service.connection > this.deleting.connection) {
          if (resumable.some((listed) => listed.session === this.deleting?.session)) {
            this.deleting = null;
            this.updateRetry();
          } else if (!service.reattaching) {
            this.deleted(service);
          }
        }
        this.act(service, resumable);
        this.notifyChats(resumable);
      }),
    );
    socket.connect();
    if (this.focusWhenBuilt) {
      this.focusWhenBuilt = false;
      this.focusInput();
    }
  }

  focusInput(): void {
    if (this.view === null) {
      this.focusWhenBuilt = true;
      return;
    }
    this.view.focusInput();
  }

  hasFocus(): boolean {
    return this.view?.hasFocus() ?? false;
  }

  isEmpty(): boolean {
    if (this.resumed || (this.intent !== null && this.intent.kind !== "launch")) {
      return false;
    }
    return this.view?.isEmpty() ?? true;
  }

  cancelTurn(): boolean {
    return this.view?.cancelTurn() ?? false;
  }

  /* Dictation port.
  toggleVoiceInput(): void {
    this.view?.toggleVoiceInput();
  }
  */

  openModeMenu(): void {
    this.view?.openModeMenu();
  }

  openModelMenu(): void {
    this.view?.openModelMenu();
  }

  lastSession(): string | null {
    return this.service?.session?.session ?? null;
  }

  sessionId(): string | null {
    if (this.released || this.intent?.kind === "launch") {
      return null;
    }
    return this.lastSession() ?? this.intent?.session ?? null;
  }

  retry(): void {
    const service = this.service;
    if (service === null || this.intent?.kind !== "failed" || this.deleting !== null) {
      return;
    }
    const session = this.intent.session;
    this.intent = session === undefined ? { kind: "launch" } : { kind: "resume", session };
    this.updateRetry();
    // An explicit retry targets the same session even before the next list arrives.
    this.act(service);
  }

  closeConversation(): void {
    if (!this.released) {
      this.service?.closeSession();
    }
  }

  chats(): readonly ResumableConversation[] {
    return this.shown(this.service?.resumable ?? []);
  }

  listChats(): Promise<readonly ResumableConversation[]> {
    const service = this.service;
    if (service === null || this.disposed) {
      return Promise.resolve([]);
    }
    service.list();
    return new Promise((resolve) => {
      const finish = (resumable: readonly ResumableConversation[]): void => {
        clearTimeout(waited);
        answered.dispose();
        this.pendingLists.delete(cancel);
        resolve(this.shown(resumable));
      };
      const cancel = (): void => {
        finish(service.resumable);
      };
      const answered = service.onDidChangeResumable(finish);
      const waited = setTimeout(cancel, LIST_WAIT_MS);
      this.pendingLists.add(cancel);
    });
  }

  watchChats(listener: (chats: readonly ResumableConversation[]) => void): { dispose(): void } {
    if (this.service === null) {
      return { dispose: () => undefined };
    }
    this.chatListeners.add(listener);
    return {
      dispose: () => {
        this.chatListeners.delete(listener);
      },
    };
  }

  discardChat(session: string): boolean {
    const service = this.service;
    if (service === null || !service.discard(session)) {
      return false;
    }
    this.discarding.set(session, service.connection);
    return true;
  }

  isDiscarding(session: string): boolean {
    return this.discarding.has(session);
  }

  isListed(session: string): boolean {
    return this.service?.resumable.some((listed) => listed.session === session) ?? false;
  }

  deleteConversation(): boolean {
    const session = this.released ? this.lastSession() : this.sessionId();
    if (
      session !== null &&
      session === this.deleting?.session &&
      this.deleting.connection === this.service?.connection
    ) {
      return true;
    }
    if (this.service === null || session === null || !this.service.discard(session)) {
      return false;
    }
    this.deleting = { session, connection: this.service.connection };
    this.discarding.set(session, this.service.connection);
    this.updateRetry();
    return true;
  }

  private shown(resumable: readonly ResumableConversation[]): readonly ResumableConversation[] {
    return resumable.filter((chat) => !this.discarding.has(chat.session));
  }

  private notifyChats(resumable: readonly ResumableConversation[]): void {
    const chats = this.shown(resumable);
    for (const listener of [...this.chatListeners]) {
      listener(chats);
    }
  }

  private act(service: AgentSessionService, resumable?: readonly ResumableConversation[]): void {
    let intent = this.intent;
    if (
      intent === null ||
      intent.kind === "failed" ||
      (service.session !== null && !this.released) ||
      (this.opened?.intent === intent && this.opened.connection === service.connection)
    ) {
      return;
    }
    const session = intent.kind === "resume" ? intent.session : undefined;
    if (session !== undefined && resumable && !resumable.some((chat) => chat.session === session)) {
      // A stale tab can start fresh. An existing transcript stays visible
      // if the server lost the session while a retry was offline.
      if (service.session !== null) {
        this.failed(session);
        return;
      }
      intent = { kind: "launch" };
      this.intent = intent;
    }
    this.opened = { intent, connection: service.connection };
    if (intent.kind === "launch") {
      service.launch();
    } else if (!this.closeDuplicateChat(intent.session, this) && service.resume(intent.session)) {
      this.released = false;
    }
  }

  private failed(session?: string): void {
    this.intent = { kind: "failed", session };
    this.updateRetry();
  }

  private updateRetry(): void {
    this.view?.setSessionRetry(
      this.intent?.kind === "failed" && this.deleting === null ? () => this.retry() : null,
    );
  }

  private deleted(service: AgentSessionService): void {
    if (this.deleting === null) {
      return;
    }
    this.deleting = null;
    this.intent = null;
    this.released = true;
    this.resumed = false;
    service.forget();
    if (this.openChats.closeIfOthers(this)) {
      return;
    }
    this.intent = { kind: "launch" };
    this.act(service);
  }
}
