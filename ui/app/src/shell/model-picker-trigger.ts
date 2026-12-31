// Scope: Render the model-picker toolbar trigger button, its `DropdownMenu` over `ModelService`, and the empty-catalog setup prompt.
// Excludes: `agent/model-service.ts` owns catalog state and `select_model` wire commands; `agent/agent-toolbar.ts` composes the toolbar row.

// The model picker trigger: a toolbar button showing the selected
// model's id, with a 9px chevron. Clicking it (or Ctrl+/, through open)
// opens a DropdownMenu of the ModelService catalog on the composer's menu
// surface - check-only selection, 230px wide, at most 320px tall - and
// picking one sends the select command through the service. The label
// never updates optimistically - the server owns the selection, so the
// trigger label follows the workbench snapshot. The menu updates in place
// as discovery publishes catalogs, even when opened before the first one.

import "./model-picker-trigger.css";

import { ICON_CHEVRON_DOWN } from "@workshop/look/icons";
import { Disposable, toDisposable } from "@workshop/platform/lifecycle";
import type { ModelService } from "../agent/model-service";
import { DropdownMenu } from "@workshop/look/dropdown";
import type { DropdownItem } from "@workshop/look/dropdown";

/** The trigger label when no model is selected. */
const NO_SELECTION_LABEL = "Select model";

/** The trigger's tooltip. */
const TRIGGER_TITLE = "Switch Model (Ctrl+/)";

/**
 * The trigger button plus its dropdown. Disposable: dispose() closes an
 * open menu, removes the click listener, and unsubscribes from the
 * service. The service is borrowed, not owned - the composition root
 * disposes it.
 */
export class ModelPickerTrigger extends Disposable {
  /** The trigger button; append it where the picker belongs. */
  readonly element: HTMLButtonElement;
  /** The empty-catalog action sits under the composer, outside its narrow toolbar. */
  readonly setup: HTMLElement;

  private readonly dropdown: DropdownMenu;
  private readonly labelSlot: HTMLSpanElement;
  private readonly refreshButton: HTMLButtonElement;

  constructor(private readonly modelService: ModelService) {
    super();

    this.element = document.createElement("button");
    this.element.type = "button";
    this.element.className = "ws-model-picker-trigger";
    this.element.title = TRIGGER_TITLE;

    this.labelSlot = document.createElement("span");
    this.labelSlot.className = "ws-model-picker-trigger__label";

    const iconSlot = document.createElement("span");
    iconSlot.className = "ws-model-picker-trigger__icon";
    iconSlot.setAttribute("aria-hidden", "true");
    // The chevron is a static string from @workshop/look, never input.
    iconSlot.innerHTML = ICON_CHEVRON_DOWN;

    this.element.append(this.labelSlot, iconSlot);

    this.setup = document.createElement("div");
    this.setup.className = "ws-model-setup";
    this.setup.setAttribute("aria-live", "polite");
    const help = document.createElement("span");
    const command = document.createElement("code");
    command.textContent = "runvil login";
    help.append("Run ", command, " in a terminal.");
    this.refreshButton = document.createElement("button");
    this.refreshButton.type = "button";
    this.refreshButton.addEventListener("click", this.refresh);
    this._register(toDisposable(() => this.refreshButton.removeEventListener("click", this.refresh)));
    this.setup.append(help, this.refreshButton);

    this.dropdown = this._register(new DropdownMenu());

    const onClick = (): void => this.showMenu();
    this.element.addEventListener("click", onClick);
    this._register(
      toDisposable(() => this.element.removeEventListener("click", onClick)),
    );

    this._register(this.modelService.onDidChangeCurrent(() => this.render()));
    this._register(this.modelService.onDidChangeModels(() => this.render()));
    this._register(this.modelService.onDidChangeRefreshing(() => this.render()));
    this.render();
  }

  /** Opens the model menu (Ctrl+/); a menu already open stays open. */
  open(): void {
    if (!this.dropdown.isOpen) {
      this.showMenu();
    }
  }

  private showMenu(): void {
    this.dropdown.show(this.element, this.items(), undefined, {
      skin: "composer",
      className: "ws-model-menu",
      placement: "above",
      label: "Chat models",
    });
  }

  private readonly refresh = (): void => {
    // The setup button disappears on success. Keep keyboard focus on the picker.
    this.element.focus();
    this.modelService.refresh();
  };

  private get refreshLabel(): string {
    return this.modelService.refreshing ? "Refreshing models..." : "Refresh models";
  }

  private items(): DropdownItem[] {
    const { models, current } = this.modelService;
    const items: DropdownItem[] = models.map(({ id }) => ({
      key: id,
      label: id,
      title: id,
      selected: id === current,
      onClick: () => this.modelService.setCurrent(id),
    }));
    items.push({
      key: "refresh_models",
      label: this.refreshLabel,
      description: models.length === 0 ? "No models found. Run runvil login in a terminal." : undefined,
      onClick: this.refresh,
    });
    return items;
  }

  private render(): void {
    const { current, models, refreshing } = this.modelService;
    this.labelSlot.textContent = current === "" ? NO_SELECTION_LABEL : current;
    this.element.setAttribute("aria-busy", String(refreshing));
    this.setup.hidden = models.length !== 0;
    this.refreshButton.disabled = refreshing;
    this.refreshButton.textContent = this.refreshLabel;
    if (this.dropdown.isOpen) {
      this.dropdown.update(this.items());
    }
  }
}
