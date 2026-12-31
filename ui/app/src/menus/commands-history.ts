// Scope: Persist and order recently accepted command palette IDs.
// Excludes: Quick-access providers own palette filtering and execution.

import { createServiceToken, registerService, type ServiceToken } from "@workshop/platform/service-registry";

/** The palette recency list consumers resolve from the registry. */
export interface CommandsHistoryContract {
  /** The recorded command ids, most recent first. */
  readonly list: readonly string[];
  /**
   * Records `id` as just run: it moves to the front, a duplicate
   * collapses, and the oldest entries drop past the cap. Empty ids are
   * ignored.
   */
  add(id: string): void;
}

/** The most ids the store keeps; adding past the cap drops the oldest. */
const MAX_ENTRIES = 50;

/** The writer the history hands the whole id list to after each change. */
export type CommandsHistoryWriter = (value: unknown) => void;

/**
 * Narrows a persisted payload to a command id list: it must be an array,
 * non-string and empty entries drop out, and duplicates collapse keeping
 * the first (most recent) occurrence. Anything else reads as no history.
 */
function readIds(initial: unknown): readonly string[] {
  if (!Array.isArray(initial)) {
    return [];
  }
  const ids: string[] = [];
  for (const item of initial as readonly unknown[]) {
    if (typeof item === "string" && item !== "" && !ids.includes(item)) {
      ids.push(item);
    }
  }
  return ids;
}

/**
 * The palette recency list. Mutations write through eagerly; a writer
 * failure leaves the in-memory list authoritative for the rest of the
 * page lifetime.
 */
export class CommandsHistory implements CommandsHistoryContract {
  private ids: readonly string[];

  /**
   * `initial` is the value the user bucket held at boot (any shape; see
   * readIds); `write` receives the whole list after each change.
   */
  constructor(
    initial: unknown = null,
    private readonly write: CommandsHistoryWriter = () => {},
  ) {
    this.ids = readIds(initial);
  }

  /** The recorded command ids, most recent first. */
  get list(): readonly string[] {
    return this.ids;
  }

  /**
   * Records `id` as just run: it moves to the front, a duplicate
   * collapses, and the oldest entries drop past the cap. Empty ids are
   * ignored.
   */
  add(id: string): void {
    if (id === "") {
      return;
    }
    this.ids = [id, ...this.ids.filter((entry) => entry !== id)].slice(0, MAX_ENTRIES);
    this.persist();
  }

  private persist(): void {
    try {
      this.write(this.ids);
    } catch {
      // The adapter reports its own failures; a throwing writer leaves
      // the in-memory list authoritative.
    }
  }
}

/** The registry token for the commands-history singleton. */
export const COMMANDS_HISTORY: ServiceToken<CommandsHistoryContract> =
  createServiceToken<CommandsHistoryContract>("workshop.commandsHistory");

// Self-registration with an empty list and a no-op writer: a consumer
// that resolves the token before the composition root re-registers it
// bound to the live adapter gets a working, unpersisted history rather
// than a wrong instance cached for the page lifetime.
registerService(COMMANDS_HISTORY, () => new CommandsHistory());
