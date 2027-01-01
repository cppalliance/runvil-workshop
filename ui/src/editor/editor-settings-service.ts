// Scope: Hold user-persisted editor toggles and publish their boolean context keys for menu checkboxes.
// Excludes: `EditorSurface` owns CodeMirror compartments and live view reconfiguration.

import { Emitter, type Event } from "@workshop/platform/event";
import type { ContextKeyService} from "@workshop/platform/context-key-service";
import { CONTEXT_KEY_SERVICE, type ContextKey } from "@workshop/platform/context-key-service";
import type { IDisposable } from "@workshop/platform/lifecycle";
import {
  createServiceToken,
  getServiceOrNull,
  registerService,
} from "@workshop/platform/service-registry";

/**
 * What Render Whitespace draws: nothing, the whitespace inside the
 * selection only (Cursor's default), or every space and tab.
 */
export type RenderWhitespace = "none" | "selection" | "all";

/** The render-whitespace modes, in menu order. */
export const RENDER_WHITESPACE_MODES: readonly RenderWhitespace[] = ["none", "selection", "all"];

/**
 * The editor settings: three on/off toggles and the render-whitespace
 * mode. The toggle actions flip the booleans; Render Whitespace's toggle
 * flips between none and all.
 */
export interface EditorSettings {
  readonly wordWrap: boolean;
  readonly renderWhitespace: RenderWhitespace;
  readonly renderControlCharacters: boolean;
  readonly columnSelection: boolean;
}

/** One setting's name. */
export type EditorSettingName = keyof EditorSettings;

/**
 * The stock values. Render Control Characters is on by default, as in
 * Cursor; Render Whitespace defaults to the selection mode, as in
 * Cursor; the other two start off.
 */
export const DEFAULT_EDITOR_SETTINGS: EditorSettings = {
  wordWrap: false,
  renderWhitespace: "selection",
  renderControlCharacters: true,
  columnSelection: false,
};

/** The context key each setting publishes to (the menus' `toggled` sources). */
export const EDITOR_SETTING_CONTEXT_KEYS: { readonly [K in EditorSettingName]: `config.editor.${K}` } = {
  wordWrap: "config.editor.wordWrap",
  renderWhitespace: "config.editor.renderWhitespace",
  renderControlCharacters: "config.editor.renderControlCharacters",
  columnSelection: "config.editor.columnSelection",
};

/**
 * The boolean a setting publishes to its context key. Every key is
 * boolean, so the Render Whitespace menu row can show a check: the mode
 * publishes true unless it is none.
 */
export function contextKeyValue<K extends EditorSettingName>(name: K, value: EditorSettings[K]): boolean {
  return name === "renderWhitespace" ? value !== "none" : value === true;
}

/** The editor-settings service consumers resolve from the registry. */
export interface EditorSettingsContract extends IDisposable {
  /** The current settings. */
  readonly settings: EditorSettings;
  /** Fires when a setting changes; the editor surfaces hook it. */
  readonly onDidChange: Event<EditorSettings>;
  /** Writes one setting; a write of the current value is a no-op. */
  set<K extends EditorSettingName>(name: K, value: EditorSettings[K]): void;
  /**
   * Flips one setting - the toggle actions' entire run body. A boolean
   * flips; Render Whitespace flips between none and all.
   */
  toggle(name: EditorSettingName): void;
}

/** The setting names, in declaration order. */
const SETTING_NAMES = [
  "wordWrap",
  "renderWhitespace",
  "renderControlCharacters",
  "columnSelection",
] as const satisfies readonly EditorSettingName[];

/** The settings that are plain on/off toggles. */
type BooleanSettingName = Exclude<EditorSettingName, "renderWhitespace">;

const BOOLEAN_SETTING_NAMES: readonly BooleanSettingName[] = ["wordWrap", "renderControlCharacters", "columnSelection"];

/** The writer the service hands each new settings object to. */
export type EditorSettingsWriter = (value: unknown) => void;

/**
 * Reads a stored Render Whitespace value: a mode string. Anything else is
 * the default.
 */
function readRenderWhitespace(value: unknown): RenderWhitespace {
  return RENDER_WHITESPACE_MODES.find((mode) => mode === value) ?? DEFAULT_EDITOR_SETTINGS.renderWhitespace;
}

/**
 * Narrows a persisted payload to EditorSettings: it must be a plain
 * object, each boolean key keeps its value only when it is a boolean,
 * Render Whitespace reads through readRenderWhitespace, and missing or
 * mistyped keys fall back to the defaults. Anything else (null, an
 * array, a string, a number) reads as the defaults.
 */
function readSettings(initial: unknown): EditorSettings {
  if (typeof initial !== "object" || initial === null || Array.isArray(initial)) {
    return DEFAULT_EDITOR_SETTINGS;
  }
  const record: Record<string, unknown> = initial as Record<string, unknown>;
  const settings: { -readonly [K in EditorSettingName]: EditorSettings[K] } = { ...DEFAULT_EDITOR_SETTINGS };
  for (const name of BOOLEAN_SETTING_NAMES) {
    const value: unknown = record[name];
    if (typeof value === "boolean") {
      settings[name] = value;
    }
  }
  settings.renderWhitespace = readRenderWhitespace(record.renderWhitespace);
  return settings;
}

/**
 * The editor settings. Mutations write through eagerly, update the
 * config.editor.* context keys, and fire onDidChange with the new
 * settings; a writer failure leaves the in-memory values authoritative
 * for the rest of the page lifetime.
 */
export class EditorSettingsService implements EditorSettingsContract {
  private current: EditorSettings;
  private readonly changeEmitter = new Emitter<EditorSettings>();
  private readonly keys: { [K in EditorSettingName]?: ContextKey<boolean> } = {};

  /** Fires when a setting changes; the editor surfaces hook it. */
  readonly onDidChange: Event<EditorSettings> = this.changeEmitter.event;

  /**
   * `initial` is the value the user bucket held at boot (any shape; see
   * readSettings); `write` receives the whole settings object after each
   * change.
   */
  constructor(
    initial: unknown = null,
    private readonly write: EditorSettingsWriter = () => {},
    contextKeys: ContextKeyService | null = getServiceOrNull(CONTEXT_KEY_SERVICE),
  ) {
    this.current = readSettings(initial);
    if (contextKeys !== null) {
      for (const name of SETTING_NAMES) {
        const declared = contextKeyValue(name, DEFAULT_EDITOR_SETTINGS[name]);
        const key = contextKeys.createKey<boolean>(EDITOR_SETTING_CONTEXT_KEYS[name], declared);
        this.keys[name] = key;
        // The declared default is already visible through getValue; only
        // a persisted override needs a write (and its change event).
        const persisted = contextKeyValue(name, this.current[name]);
        if (persisted !== declared) {
          key.set(persisted);
        }
      }
    }
  }

  /** The current settings. */
  get settings(): EditorSettings {
    return this.current;
  }

  /** Writes one setting; a write of the current value is a no-op. */
  set<K extends EditorSettingName>(name: K, value: EditorSettings[K]): void {
    if (this.current[name] === value) {
      return;
    }
    this.current = { ...this.current, [name]: value };
    this.persist();
    this.keys[name]?.set(contextKeyValue(name, value));
    this.changeEmitter.fire(this.current);
  }

  /**
   * Flips one setting - the toggle actions' entire run body. A boolean
   * flips; Render Whitespace flips between none and all, so from the
   * default selection (shown checked) the first flip turns it off.
   */
  toggle(name: EditorSettingName): void {
    if (name === "renderWhitespace") {
      this.set("renderWhitespace", this.current.renderWhitespace === "none" ? "all" : "none");
      return;
    }
    this.set(name, !this.current[name]);
  }

  private persist(): void {
    try {
      this.write(this.current);
    } catch {
      // The adapter reports its own failures; a throwing writer leaves
      // the in-memory values authoritative.
    }
  }

  dispose(): void {
    this.changeEmitter.dispose();
  }
}

/** The registry token for the editor-settings singleton. */
export const EDITOR_SETTINGS_SERVICE =
  createServiceToken<EditorSettingsService>("workshop.editorSettings");

// Self-registration with the defaults and a no-op writer: a consumer that
// resolves the token before the composition root re-registers it bound to
// the live adapter gets working, unpersisted settings rather than a wrong
// instance cached for the page lifetime.
registerService(EDITOR_SETTINGS_SERVICE, () => new EditorSettingsService());
