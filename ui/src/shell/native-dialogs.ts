// Scope: Wrap native desktop pickers, quit, Tauri event emission, and OS file-drop bridges behind capability checks.
// Excludes: Feature callers own workspace grants, editor saves, window chrome controls, and browser fallback dialogs.

import { toDisposable, type IDisposable } from "@workshop/platform/lifecycle";
import { errorText } from "../transport/error-catalog";

export interface NativeDialogFilter {
  readonly name: string;
  readonly extensions: string[];
}

export interface PickFileOptions {
  readonly title: string;
  readonly filters?: NativeDialogFilter[];
}

export interface PickSavePathOptions {
  readonly title: string;
  readonly defaultPath?: string;
  readonly filters?: NativeDialogFilter[];
}

/** True when the page runs inside the desktop Tauri webview rather than a plain browser. */
export function hasDesktopRuntime(): boolean {
  return typeof window !== "undefined" && window.__TAURI_INTERNALS__ !== undefined;
}

/** Opens the native single-file picker; returns null when unavailable, canceled, or refused. */
export async function pickFile(options: PickFileOptions): Promise<string | null> {
  if (!hasDesktopRuntime()) {
    return null;
  }
  try {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({
      directory: false,
      multiple: false,
      title: options.title,
      ...(options.filters === undefined ? {} : { filters: options.filters }),
    });
    return typeof picked === "string" ? picked : null;
  } catch (error: unknown) {
    console.warn(`native file picker failed: ${errorText(error)}`);
    return null;
  }
}

/** Opens the native folder picker; returns null when unavailable, canceled, or refused. */
export async function pickDirectory(title: string): Promise<string | null> {
  if (!hasDesktopRuntime()) {
    return null;
  }
  try {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({
      directory: true,
      multiple: false,
      title,
    });
    return typeof picked === "string" ? picked : null;
  } catch (error: unknown) {
    console.warn(`native folder picker failed: ${errorText(error)}`);
    return null;
  }
}

/** Opens the native save-path dialog; returns null when unavailable, canceled, or refused. */
export async function pickSavePath(options: PickSavePathOptions): Promise<string | null> {
  if (!hasDesktopRuntime()) {
    return null;
  }
  try {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const picked = await save({
      title: options.title,
      ...(options.defaultPath === undefined ? {} : { defaultPath: options.defaultPath }),
      ...(options.filters === undefined ? {} : { filters: options.filters }),
    });
    return typeof picked === "string" ? picked : null;
  } catch (error: unknown) {
    console.warn(`native save dialog failed: ${errorText(error)}`);
    return null;
  }
}

/** Emits a desktop Tauri event when running in the desktop app, logging and swallowing refusal. */
export async function emitDesktopEvent(event: string, payload?: unknown): Promise<void> {
  if (!hasDesktopRuntime()) {
    return;
  }
  try {
    const { emit } = await import("@tauri-apps/api/event");
    await emit(event, payload);
  } catch (error: unknown) {
    console.warn(`${event}: ${errorText(error)}`);
  }
}

/** Invokes the desktop app's native quit command when running in the desktop app, swallowing refusal. */
export async function quitDesktop(): Promise<void> {
  if (!hasDesktopRuntime()) {
    return;
  }
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("quit");
  } catch (error: unknown) {
    console.warn(`quit: ${errorText(error)}`);
  }
}

/** The native event the desktop app dispatches when OS files land on the window. */
const FILE_DROP_EVENT = "runvil:file-drop";

/** The web message the Windows WebView2 file-drop bridge listens for. */
const DROP_MESSAGE = "workspace-drop";

/** The WebView2 script bridge, present only in the Windows desktop app. */
interface WebView2Bridge {
  readonly postMessageWithAdditionalObjects?: (message: string, objects: readonly File[]) => void;
}

/**
 * Posts dropped DOM `File` objects to the Windows WebView2 bridge so the
 * desktop app can resolve their real OS paths and answer with `runvil:file-drop`.
 */
export function postDesktopDroppedFiles(files: ArrayLike<File> | undefined): void {
  if (!hasDesktopRuntime() || files === undefined || files.length === 0) {
    return;
  }
  const bridge = (window as { chrome?: { webview?: WebView2Bridge } }).chrome?.webview;
  bridge?.postMessageWithAdditionalObjects?.(DROP_MESSAGE, Array.from(files));
}

function readDroppedPaths(event: Event): readonly string[] | null {
  if (!("detail" in event)) {
    return null;
  }
  const { detail } = event as CustomEvent<unknown>;
  if (typeof detail !== "object" || detail === null || !("paths" in detail)) {
    return null;
  }
  const { paths } = detail;
  if (!Array.isArray(paths) || paths.length === 0 || !paths.every((path) => typeof path === "string")) {
    return null;
  }
  return paths;
}

/**
 * Subscribes to validated OS file-drop path batches (`runvil:file-drop`) in
 * the desktop app; returns a no-op disposable in a plain browser.
 */
export function onDesktopFileDrop(listener: (paths: readonly string[]) => void): IDisposable {
  if (!hasDesktopRuntime()) {
    return toDisposable(() => {});
  }
  const onFileDrop = (event: Event): void => {
    const paths = readDroppedPaths(event);
    if (paths !== null) {
      listener(paths);
    }
  };
  window.addEventListener(FILE_DROP_EVENT, onFileDrop);
  return toDisposable(() => window.removeEventListener(FILE_DROP_EVENT, onFileDrop));
}
