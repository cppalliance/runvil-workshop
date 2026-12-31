// Scope: Hold the server-published model catalog, selected model ID, readiness, and refresh state behind `MODEL_SERVICE`.
// Excludes: `transport/workshop-socket.ts` sends `select_model` and `refresh_models` frames; `shell/model-picker-trigger.ts` renders the picker UI.

// The shared model-selection state. App-aware and DOM-free: the
// composition root constructs one instance, injecting the socket's
// model commands and catalog push, and the agent toolbar's model picker
// reads it through the service registry; consumers read the state
// directly or subscribe to the change events.
//
// The server owns the selection. setCurrent is a command: it sends a
// select_model event through the injected send function and mutates
// nothing. State changes only when the server's workbench snapshot
// arrives. Applying the selection and readiness never sends, so a snapshot can
// never echo back onto the wire. A refresh requests another catalog;
// the current catalog stays usable while discovery runs.

import { Emitter, type Event } from "@workshop/platform/event";
import { Disposable } from "@workshop/platform/lifecycle";
import type { CatalogModel } from "../transport/protocol";
import { createServiceToken, type ServiceToken } from "@workshop/platform/service-registry";

/**
 * Owns the model catalog and the current model selection shared by every
 * Agent tab's toolbar picker.
 */
export class ModelService extends Disposable {
  private _models: readonly CatalogModel[] = [];
  private _current = "";
  private ready = false;
  private _refreshing = false;

  private readonly _onDidChangeRefreshing = this._register(new Emitter<boolean>());
  readonly onDidChangeRefreshing = this._onDidChangeRefreshing.event;

  private readonly _onDidChangeModels = this._register(
    new Emitter<readonly CatalogModel[]>(),
  );
  /** Fires with the new catalog after every setModels call. */
  readonly onDidChangeModels: Event<readonly CatalogModel[]> = this._onDidChangeModels.event;

  private readonly _onDidChangeCurrent = this._register(new Emitter<string>());
  /** Fires with the current id whenever the selection or its readiness changes. */
  readonly onDidChangeCurrent: Event<string> = this._onDidChangeCurrent.event;

  /**
   * @param sendSelect Puts one select_model event on the wire (the
   * composition root injects WorkshopSocket.selectModel); returns false
   * when nothing was sent so the caller can surface the failure.
   * @param onModels The socket's catalog push (WorkshopSocket.onModels);
   * when given, the service subscribes itself, so a pushed catalog
   * refreshes the state without composition-root wiring.
   * @param sendRefresh Requests a fresh catalog over the same socket.
   */
  constructor(
    private readonly sendSelect: (id: string) => boolean,
    onModels?: Event<readonly CatalogModel[]>,
    private readonly sendRefresh: () => boolean = () => false,
  ) {
    super();
    if (onModels !== undefined) {
      this._register(onModels((models) => this.setModels(models)));
    }
  }

  /** The model catalog, as fetched at boot or pushed by the server. */
  get models(): readonly CatalogModel[] {
    return this._models;
  }

  /** The selected model's id, or "" when no model is selected. */
  get current(): string {
    return this._current;
  }

  /** A catalog can change before the matching selection snapshot arrives. */
  get hasSelectedModel(): boolean {
    return this._current !== "" && this._models.some((model) => model.id === this._current);
  }

  get chatReady(): boolean {
    return this.ready && this.hasSelectedModel;
  }

  get refreshing(): boolean {
    return this._refreshing;
  }

  /** All tabs share the server's one outstanding refresh per connection. */
  refresh(): void {
    if (!this._refreshing && this.sendRefresh()) {
      this._refreshing = true;
      this._onDidChangeRefreshing.fire(true);
    }
  }

  /** A full catalog, refusal or disconnect releases the refresh control. */
  finishRefresh(): void {
    if (this._refreshing) {
      this._refreshing = false;
      this._onDidChangeRefreshing.fire(false);
    }
  }

  /**
   * Records a catalog. The selection is untouched: the server owns it and
   * reconciles it against the new catalog in its next workbench snapshot.
   */
  setModels(entries: readonly CatalogModel[]): void {
    this._models = entries;
    this.finishRefresh();
    this._onDidChangeModels.fire(entries);
  }

  /**
   * Asks the server to select `id`. A command, not a mutation: the
   * selection changes only when the workbench snapshot confirming it
   * arrives through applySelected. Returns false when the send failed.
   */
  setCurrent(id: string): boolean {
    return this.sendSelect(id);
  }

  /**
   * The server can change readiness without changing the selected id.
   * Apply both before notifying the picker and composer.
   */
  applySelected(id: string | null, chatReady: boolean): void {
    const next = id ?? "";
    if (next === this._current && chatReady === this.ready) {
      return;
    }
    this._current = next;
    this.ready = chatReady;
    this._onDidChangeCurrent.fire(next);
  }
}

/**
 * The registry token for the composition root's ModelService. Panels
 * resolve the shared catalog and selection through the service registry
 * instead of receiving them through the dock's createComponent seam.
 * Registered by the composition root at boot; unregistered in tests that
 * drive panels standalone.
 */
export const MODEL_SERVICE: ServiceToken<ModelService> =
  createServiceToken<ModelService>("workshop.model");
