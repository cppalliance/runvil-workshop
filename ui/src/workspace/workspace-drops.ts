// Scope: Suppress browser file-drop navigation, post `/workspace/grant` requests for dropped paths, and dispatch `workshop:file-drop` to drop-target panels.
// Excludes: `shell/native-dialogs.ts` owns the desktop OS file-drop bridge; target panels (`run-panel.ts`, `workshop-panel.ts`) load granted paths.

// Native file drops in the desktop app. The page cannot read real OS
// paths from an HTML5 drop (Chromium hides them), so `shell/native-dialogs.ts`
// bridges DOM File objects to the desktop shell and delivers validated OS
// path batches through `onDesktopFileDrop`, which this module grants through
// the workspace HTTP API. Desktop mode never reads file bytes merely because
// a file was dragged onto the window. In a plain browser no native drop bridge
// exists and normal HTML drag/drop of file contents keeps working untouched.
//
// The desktop app never touches the OS drop itself (the webview's own drop
// target is what keeps HTML5 drag-and-drop alive for Dockview), so the page
// must suppress the browser's default file-drop action - navigating away to
// the dropped file - itself. Only drags of OS files are suppressed;
// in-page drags (Dockview tabs) are untouched.

import { err, ok } from "@workshop/platform/result";

import { DisposableStore, toDisposable, type IDisposable } from "@workshop/platform/lifecycle";
import { CatalogError, ErrorCatalog, errorText, type Result } from "../transport/error-catalog";
import { onDesktopFileDrop, postDesktopDroppedFiles } from "../shell/native-dialogs";
import type { StatusBar } from "@workshop/platform/status-bar";
import { WORKSPACE_CHANGED_EVENT } from "./workspace-events";

/**
 * Fired on a drop target element (one marked data-ws-file-drop) after
 * the dropped paths have been granted, so the owning panel can load
 * them. Dispatched only when the HTML5 drop landed on the target; a
 * drop anywhere else grants without dispatching, as before.
 */
export const WORKSPACE_FILE_DROP_EVENT = "workshop:file-drop";

/** Extracts the server's error message from a failed grant response. */
function grantErrorMessage(body: unknown, status: number): string {
  if (typeof body === "object" && body !== null && "error" in body) {
    const { error } = body;
    if (
      typeof error === "object" &&
      error !== null &&
      "message" in error &&
      typeof error.message === "string"
    ) {
      return error.message;
    }
  }
  return `POST /workspace/grant answered ${status}`;
}

/**
 * Grants one path through the workspace API. Shared with the Workshop
 * tree's Add Folder flow, which grants picked and typed paths the same
 * way a drop does. Never throws: the outcome is a typed Result, with
 * transport failures and refusals distinguished by their catalog code.
 */
export async function grantPath(path: string): Promise<Result<void>> {
  let response: Response;
  try {
    response = await fetch("/workspace/grant", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ path }),
    });
  } catch (error) {
    return err(
      new CatalogError(ErrorCatalog.Transport, `POST /workspace/grant: ${errorText(error)}`, {
        cause: error,
      }),
    );
  }
  const body: unknown = await response.json();
  if (!response.ok) {
    return err(
      new CatalogError(ErrorCatalog.GrantRefused, grantErrorMessage(body, response.status), {
        status: response.status,
      }),
    );
  }
  return ok(undefined);
}

/**
 * Grants every dropped path in order. Per-path failures paint the status
 * bar and do not stop the remaining grants. Successful grants confirm on
 * the status bar and announce the change so the Workshop tree refreshes -
 * without this the drop works but nothing visible happens.
 */
async function grantDroppedPaths(
  paths: readonly string[],
  statusBar: StatusBar,
): Promise<void> {
  let granted = 0;
  for (const path of paths) {
    const result = await grantPath(path);
    if (result.ok) {
      granted += 1;
      statusBar.showLocal(`Added ${path} to the Workshop`, "info");
    } else {
      statusBar.showLocal(`Could not open ${path}: ${result.error.message}`, "error");
    }
  }
  if (granted > 0) {
    window.dispatchEvent(new CustomEvent(WORKSPACE_CHANGED_EVENT));
  }
}

/** True when a drag holds OS files rather than an in-page payload. */
function isFileDrag(event: DragEvent): boolean {
  const types = event.dataTransfer?.types;
  return types !== undefined && Array.from(types).includes("Files");
}

/**
 * Listens for the app's native drop event and grants each dropped path
 * through the workspace API. Active only in the desktop app; in a plain
 * browser there is no native drop source and the grant listener is never
 * installed. The file-drag default suppression is installed everywhere:
 * dropping a file must never navigate the page away, desktop or browser.
 * Returns the disposable owning every window listener wired here.
 */
export function setupWorkspaceDrops(statusBar: StatusBar): IDisposable {
  const store = new DisposableStore();
  const onDragOver = (event: DragEvent): void => {
    if (isFileDrag(event)) event.preventDefault();
  };
  window.addEventListener("dragover", onDragOver);
  store.add(toDisposable(() => window.removeEventListener("dragover", onDragOver)));
  // The element under an OS drop, when it is (or is inside) a marked
  // drop target; `onDesktopFileDrop` answers with the validated OS paths,
  // and the target gets them after the grants complete.
  let pendingDropTarget: Element | null = null;
  const onDrop = (event: DragEvent): void => {
    if (isFileDrag(event)) {
      event.preventDefault();
      const target = event.target;
      pendingDropTarget =
        target instanceof Element ? target.closest("[data-ws-file-drop]") : null;
      postDesktopDroppedFiles(event.dataTransfer?.files);
    }
  };
  window.addEventListener("drop", onDrop);
  store.add(toDisposable(() => window.removeEventListener("drop", onDrop)));
  store.add(
    onDesktopFileDrop((paths) => {
      const target = pendingDropTarget;
      pendingDropTarget = null;
      void grantDroppedPaths(paths, statusBar)
        .then(() => {
          target?.dispatchEvent(
            new CustomEvent(WORKSPACE_FILE_DROP_EVENT, { detail: { paths } }),
          );
        })
        .catch((error: unknown) => {
          statusBar.showLocal(`Could not open the dropped files: ${(error as Error).message}`, "error");
        });
    }),
  );
  return store;
}
