// Scope: Map `ResumableConversation` entries into `DropdownItem` rows keyed by session ID for the chat history menu.
// Excludes: `agent-commands.ts` opens the dropdown, handles context-menu deletion, and routes row selection.

import type { DropdownItem } from "@workshop/look/dropdown";
import type { ResumableConversation } from "../transport/protocol";

interface HistoryActions {
  empty(): void;
  open(session: string): void;
  contextMenu(session: string, row: HTMLElement, point: Readonly<{ x: number; y: number }>): void;
}

/** Titles can repeat. Both history actions and the current marker use the session id. */
export function chatHistoryItems(
  chats: readonly ResumableConversation[],
  current: string | null,
  actions: HistoryActions,
): DropdownItem[] {
  if (chats.length === 0) {
    return [{ label: "No chat history", onClick: () => actions.empty() }];
  }
  return chats.map(({ session, title }) => ({
    label: title,
    title,
    key: session,
    current: session === current,
    onClick: () => actions.open(session),
    onContextMenu: (row, point) => actions.contextMenu(session, row, point),
  }));
}
