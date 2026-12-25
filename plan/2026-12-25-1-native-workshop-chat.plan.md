---
name: Native Workshop Chat
overview: Give Workshop a native Rust chat loop with in-memory conversations, direct inference and model-facing Plugin tools. Remove Gateway and chat journaling, preserve the editor and park speech. Limit implementation to runvil-workshop.
todos:
  - id: park-speech
    content: "Commit 1: Comment out speech activation and edit-box wiring, preserve the implementation and verify typed chat."
    status: in_progress
  - id: memory-only
    content: "Commit 2: Remove chat journaling and disk resume. Keep in-process chat history, reconnect, tabs and cancellation."
    status: pending
  - id: chat-boundary
    content: "Commit 3: Make the panel and socket chat-only, with Workshop-owned events independent of prompt execution."
    status: pending
  - id: native-chat
    content: "Commit 4: Switch to the tested direct client, tool-only Packs and Rust turn loop together with compatible pins."
    status: pending
  - id: retire-gateway
    content: "Commit 5: Remove Gateway crates, supervision, server integration and controls while preserving the direct model picker."
    status: pending
  - id: ship-and-test
    content: "Commit 6: Clean up packaging and CI, update docs and verify native chat, desktop startup and the dependency tree."
    status: pending
isProject: false
---

# Native Rust chat for Workshop

Workshop owns one Rust chat loop. Runvil Agent owns prompt execution and credential setup through `runvil login`. Workshop reads that store and contacts providers directly. Only change `runvil-workshop` on its current branch. Leave Core, Agent, the Plugin ABI, the speech port and the separate installer repo alone.

Chat lives in the running Workshop process. Restarting Workshop starts fresh. The editor, workspace files, preferences and Agent’s stored credentials retain their existing lifetimes.

Workshop consumes model-facing tools only. The existing Plugin contract allows the caller to skip both preludes. Accept transitive Lua linkage; skip native prelude installation and Lua source evaluation. This is a Workshop policy, not a new capability flag or ABI change.

## Six local commits

1. **Park speech.** Comment out capture startup and metering in [main.ts](runvil-workshop/crates/workshop/ui/src/main.ts), fallback capture and STT wiring in [agent-session-view.ts](runvil-workshop/crates/workshop/ui/src/parts/agent/agent-session-view.ts), and microphone actions in [chat-box.ts](runvil-workshop/crates/workshop/ui/src/parts/chatbox/chat-box.ts). Also disable the shortcut, command, desktop microphone grants and realtime route. Preserve capture, transcription, tentative text, worklet and tests for the future Core port. Verify typing, Send, Stop and file drops still work and opening chat never requests a microphone.

2. **Make conversations memory-only.** Replace journal-backed session lookup in [agents.rs](runvil-workshop/crates/workshop/server/src/agents.rs) with the running server’s conversation map. Detaching a socket or closing a tab can release live work without erasing the in-memory transcript. Reattach by session ID, discard explicitly, and clear everything at process exit. Remove the private journal crate, disk scans, replay, recovery and saved chat restoration. Leave existing files untouched and keep Turso for workspace storage. Test disconnect, discard and a fresh process against the same workspace.

3. **Separate the chat UI from prompt execution.** Give [conversation.rs](runvil-workshop/crates/workshop/agents/src/conversation.rs) and [the socket layer](runvil-workshop/crates/workshop/server/src/agents/socket.rs) Workshop-owned controls and events. Keep tabs, indexed reconnect, input queuing, streaming, Stop and next input. Remove prompt discovery, overrides, the agent picker, and references to disk resume from [agent-session.ts](runvil-workshop/crates/workshop/ui/src/services/agent-session.ts) and the panel. Retain Markdown editing and read-only contract inspection; remove the inert Run action.

4. **Switch the runtime and pins together.** Verify the three components below independently in an isolated build before integration. Update [Cargo.toml](runvil-workshop/Cargo.toml), [pin checks](runvil-workshop/crates/build-xtask/src/harness_pin.rs) and structural checks for Agent’s Core revision e3861dd8 and matching Plugin SDK 0.14. Replace [the broker](runvil-workshop/crates/workshop/server/src/agents/broker.rs), `harness_for` and [chat.md](runvil-workshop/crates/workshop/agents/agents/chat.md). Retire the Engine and Harness runners.
   - **Inference:** Resolve `runvil-keys` endpoints and roles in Rust. Use direct discovery for the picker and `BrokerPool` for inference. Switch the catalog and broker together so Gateway cannot overwrite the selection. Refresh on retry after `runvil login`. Model changes apply to the next round. Keep credentials out of UI state, transcripts and diagnostics.
   - **Tools:** Adapt [the direct Pack test](runvil-workshop/crates/workshop/server/tests/it/std_real_directory.rs). Use `harness-plugin-loader` for std, bash, web and the configured linked MCP Plugin. Render and call tools with workspace mounts, write policy, trust and cancellation through `ToolContext` and `ToolFiles`. Scope Brave credentials to the web Plugin. Verify a Pack offering tools and both preludes works without invoking either prelude. Drop the prelude-only urls Plugin from Workshop’s shipped set.
   - **Turns:** Follow [Core’s Rust exchange example](runvil-core/crates/runvil-types/src/lib.rs). Stream previews, authorize only the final `pending_calls()`, append `exchange(results)` to memory and repeat within a tool limit. Preserve compaction, stop and retry after failures. Reconnecting displays existing history without reissuing tools.

5. **Remove Gateway from the running app.** Remove Gateway and discovery crates, desktop supervision, startup requirements, admin and inference proxies, profiles, restart controls, settings, menus, status and socket messages. Remove the obsolete Gateway relay while preserving the dormant speech implementation. Simplify [server startup](runvil-workshop/crates/workshop/server/src/app.rs) and the desktop bridge.

6. **Clean up delivery and verify.** Remove sidecar pins, staging scripts, [sidecar build logic](runvil-workshop/crates/build-workshop/src/main/sidecar.rs), Tauri entries and CI downloads and stubs. Update docs and repo rules. Exercise the [chat behavior suite](runvil-workshop/crates/workshop/server/tests/it/chat_gate.rs) with a direct local provider, including real file and shell calls, MCP, optional web search, credential refresh, model switches, compaction, cancellation and reconnect. Verify restart starts empty and chat writes no journal. Run Rust and UI checks from [AGENTS.md](runvil-workshop/AGENTS.md), build and launch on Windows without a sidecar, and inspect the production dependency tree. Report any platform or live-provider checks left unverified.

## Sequencing and scope

Speech suspension, direct provider tests and direct Pack tests can proceed independently. The turn loop consumes the selected model, rendered tools and session history. Verify one streamed tool round and its follow-up before replacing the old runtime. The two Plugin contract revisions conflict in one Cargo graph, so switch pins once. Keep behavior tests with each change.

Confidence: high on the Workshop-only boundary because tool calls and prelude installation are separate. Medium on matching compaction and cancellation behavior until the native loop passes the existing chat tests.