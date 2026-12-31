# Runvil Workshop

- Keep all code inside top-level directories named `crates/` or `ui/`.
- Keep local checks aligned with CI: if it passes locally, it should pass remotely.
- Fix warnings and surplus output at the source so tool output stays quiet and cheap.
- While major version is 0, there are no users: never add backward-compatibility features or legacy code, and never describe how it used to work.
- Never commit plan files or scratch logs to the repository.
- Every crate, every reusable UI package, and every UI source or test area directory has an `AGENTS.md` starting with `# <name>` and one short paragraph (under 80 words) in plain, short sentences without chained clauses: one sentence stating its single responsibility, one stating what it refuses to own or depend on, and up to two on its most surprising constraints. Omit lists of files, symbols, counts, tools, Packs, and dependencies, and do not repeat root rules. If a crate's responsibility does not fit in one sentence, split the crate.
- Every aggregate directory (`crates/`, `ui/`, `ui/src/`, `ui/unit/`, `ui/test/`) has an `AGENTS.md` starting with `# <Family>` and one short paragraph (under 80 words): what its children have in common, what belongs in a subdirectory, what stays at the root, where exceptions go, and why. Follow with family-wide rules that apply to everything below it. Omit lists of crates, files, symbols, counts, and dependencies, and do not repeat root rules.
- A line stays in any `AGENTS.md` only if it is non-obvious (not clear from code, types, or manifests), stale-proof (names no files, symbols, counts, or dependency lists), at the right level (applies to everything below it without repeating an ancestor), and actionable (prevents a real mistake or changes an edit decision). Rewrite a critical rule without the names if it fails only stale-proof; otherwise move detailed behavior to code comments or docs.

## Definitions

The terms below have exactly one meaning each, everywhere in this repository: code comments, docs, rulebooks, and plans. Write them capitalized.

- **Engine**: the `runvil-*` crates. The Engine parses a prompt and steps a run. Whenever a run needs a model reply, a Pack's render of the tools a section offers it, a Pack tool's result, a timer, or a file operation, the Engine emits an effect and waits for its caller to answer it. In production the caller is the Harness.
- **Harness**: the prompt runner in `runvil-core`. The Harness steps the Engine, performs every effect, returns each answer, and records every run through the recorder the Host supplies. Production code runs prompts only through the Harness.
- **Host**: an application that runs prompts through the Harness, such as Runvil Agent or Papergate. The Host makes every policy decision. It may also use the Engine's parser and types to read prompts and show events.
- **Pack**: code which installs an optional native prelude, an optional Lua prelude, and zero or more tools.
- **Plugin**: an entry point which installs zero or more Packs.
- **Static Set**: the tools a section entry renders into the model's tool list at its first loop round, the first round a `models.loop` call sends. It is frozen after that.
- **Dynamic Set**: the tools the model finds and calls through the Engine's two discovery tools.

### Using the terms

- "Host", in any capitalization, means only the Host. Other senses use another word: "machine", "real files", "Engine globals", "Engine call", the part's own name ("the desktop app"), or a verb such as run, serve, embed, or hold.
- "Engine", "Harness", and "Plugin" mean only the defined terms. Anything else gets a qualified lowercase name, such as a Tauri plugin. This repository's own checks are "structural checks", "test support", or "fixtures".
- Names defined elsewhere keep their own meaning (the HTTP `Host` header, Cargo's `harness = false`), crate names are written as they are, and quotations of people stay verbatim.
- The repository's wording guard enforces these rules in every `AGENTS.md`, every `//! ## Invariants` crate doc, and every `.cursor/rules` file.

## Principles

- Design for human review. A reviewer reads one crate at a time: its code, its surface (every item another crate can name, methods, fields, and variants included), and the items it names from other crates. Keep all three small, and prefer more, smaller crates to fewer, larger ones.
- Do more with less. Before building, check whether existing facilities subsume the work: reuse one; else make the smallest improvement that enables the feature, preferring one that serves a problem class beyond this case when it costs no more; else add a new facility, which needs a material benefit beyond tidiness. Prefer simple primitives that generalize over mechanisms specified as a list of requirements.
- Error and status messages assume a model reads them: concise, factual, and self-contained, naming what is missing or unmet with required versus actual.
- Change stored formats, schemas, and APIs freely while major version is 0, and never bump a format, schema, or crate version number.

## Engineering

- The server owns work, files, credentials, and authority without requiring a physical display, native modal, or shared filesystem; the client owns interaction with the user's device. Keep that boundary even when both run in one process.
- Workshop runs native Rust chat over `cppalliance/runvil-core` with credentials configured through `runvil login`, while Runvil Agent runs prompts and `cppalliance/runvil` builds installers from the Workshop bundle.
- Prefer types and compiler checks, then behavior tests and deterministic fault injection. Gate on yes/no properties, never on a score threshold that ordinary work edits.
- Behavior changes ship with tests in the same change. Preserve product and behavior tests during refactors.
- A Cargo feature gates a real constraint such as a toolchain requirement or heavy native build, not product shape. Feature-disabled builds must not leak optional types into core paths.
- Chat history lives in memory for the process lifetime. Each round uses the current direct model selection. Use only model-facing tools from Packs; skip both native and Lua preludes. Keep provider credentials out of transcripts, diagnostics, and UI state.
- Runtime and serve paths never compile native dependencies or invoke build tools.
- Unsafe code stays in its explicitly owned boundary.
- Comments explain a non-obvious constraint, ordering requirement, or workaround. A platform or external-bug workaround cites its upstream issue URL.
- JSON that reaches a recorder or a replay comparison round-trips exactly: object keys sorted, numbers finite, parsed with `float_roundtrip`. A value derived and then logged is rounded to its meaningful precision at the source.

## Verification

- Rust tests: `cargo nextest run --locked --workspace --exclude workshop --exclude workshop-server --exclude workshop-server-api --all-features`, and `cargo nextest run --locked -p workshop -p workshop-server -p workshop-server-api`.
- Rust lint: `cargo clippy --workspace --exclude workshop --exclude workshop-server --exclude workshop-server-api --all-targets --all-features`, and `cargo clippy -p workshop -p workshop-server -p workshop-server-api --all-targets`, both with `CARGO_BUILD_WARNINGS=deny`. Clippy covers `cargo check`, so never run a standalone `cargo check --workspace`.
- Rust format: `cargo fmt --all --check`.
- Rust docs: `cargo doc --workspace --no-deps --all-features --exclude workshop --exclude workshop-server --exclude workshop-server-api`, with `RUSTDOCFLAGS="-D warnings"`. Clippy does not run rustdoc lints, so never skip this.
- Custom lints: `cargo dylint --all -- --locked --workspace --all-targets --all-features`, with `cargo-dylint` and `dylint-link` installed. The lints and their UI tests live in `cppalliance/dylints`, at the `rev` the root `Cargo.toml`'s `[workspace.metadata.dylint]` pins; a new lint lands there first.
- Structural checks: `cargo test -p build-xtask` and `cargo xtask tidy`.
- UI install, typecheck, and tests: `npm ci --prefix ui`, `npm --prefix ui run typecheck && npm --prefix ui run typecheck --workspaces --if-present`, `npm --prefix ui run test:unit`, and `npm --prefix ui run build && npm --prefix ui test && npm --prefix ui test --workspaces --if-present`.
- Wording: `node --test ui/unit/docs-claims.mjs`, from any directory, no `npm ci` needed.

## Structural Rules

- If Cargo rejects a dependency cycle, the design is wrong, not the graph.
- Pseudo-random test input comes only from a fixed seed that the failure prints. Temporary directory names come from the test's name, the process id, and a counter.
- One file holds one domain concept with no length limit. Split a file only when it holds a second unrelated concept.
- Single-concept crates may keep their implementation in the crate root module; multi-module crates use Cargo's standard parent-file and child-directory module layout without inline `mod` blocks, and never keep a child directory for a single production submodule.
- Unit tests sit in a `#[cfg(test)] mod tests` block at the bottom of the module under test when small, or in a hyphenated sibling test file wired with `#[path]` (splitting large suites into `<stem>-<topic>` siblings); top-level `tests/` and `benches/` trees follow Cargo's conventions.

## SPA and CSS Rules

- Workshop UI stylesheets use custom properties from the shared `@workshop/look` token tiers and the root stylesheet entry's component token block, never raw color, size, or spacing values.
- Every persisted UI value goes through the server-backed `ui-storage` adapter rather than browser storage. Account state (preferences and ephemera such as editor toggles, zoom, recent files, and command history) goes to the user-state bucket (`workshop-user-state`, `/user/state`). Workspace-scoped state, anything that should travel with the **rvwork** workspace document, goes to the workspace-file state bucket (`/workspace/file/state`). A new persisted value is a new allow-listed key in one of those buckets, added on the server first.
