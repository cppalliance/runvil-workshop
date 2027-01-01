[![CI](https://github.com/cppalliance/runvil-workshop/actions/workflows/ci.yml/badge.svg)](https://github.com/cppalliance/runvil-workshop/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-BSL--1.0-blue.svg)](LICENSE)

# Runvil Workshop

Workshop is the desktop app for [Runvil](https://github.com/cppalliance/runvil). Open a folder, edit files, and chat with a model beside the editor. The Rust chat loop keeps conversations in memory until you quit Workshop. Use Runvil Agent to run Markdown prompts.

![Workshop with a folder open, a file in the editor, and an agent answering in the chat panel](images/workshop-window.jpg)

The [Workshop guide](https://runvil.org/workshop/) explains how to use it.

## Install and start a chat

The [Runvil releases](https://github.com/cppalliance/runvil/releases) provide installers for each platform. Workshop checks for updates when it starts.

1. Run `runvil login` in a terminal to configure a model provider with the Runvil CLI.
2. Open Workshop, refresh the model list, and select a chat model.
3. Send a message from the chat panel.

Workshop routes model discovery and inference through the shared local Runvil daemon (`runvil serve`), starting it automatically when needed, so all Runvil tools share one model catalog, rate limiter, and credential store without Workshop holding raw model API keys. After changing providers or credentials with `runvil login`, refresh the model list again.

## Dictate a message

Click the microphone in an empty chat box, or press Ctrl+Shift+Space (Cmd+Shift+Space on Mac) to dictate at the cursor or replace a selection. The first use downloads and verifies the local Whisper runtime, English models and Silero detector. Workshop shows preparation in the status bar. Click again to cancel preparation. After the microphone starts, the red indicator and level meter show that you are recording.

Dim words can still change. Click the microphone or press the shortcut again to finish and edit the transcript. Undo restores the previous selection in one step. Pressing Enter during dictation sends the visible draft immediately.

Workshop processes audio locally and caches speech files in the `speech` folder of its state directory (normally `~/.runvil/speech`). Chat receives only the text you send.

## Build from source

You need the Rust toolchain that `rust-toolchain.toml` names and Node.js 22. Linux also needs Tauri's system packages: `libwebkit2gtk-4.1-dev`, `libssl-dev`, and `librsvg2-dev`.

```text
npm ci --prefix ui
cargo workshop
```

- `npm ci` installs the UI's dependencies and the pinned Tauri CLI.
- `cargo workshop` builds `target/debug/rv-workshop` (`rv-workshop.exe` on Windows) with the bashkit, mcp, std, terminal, and web Plugins linked statically.
- `target/debug/rv-workshop --plugins` lists the Plugins Workshop loads and their versions.

`cargo workshop bundle` builds one platform's Tauri bundle in release. The installers in `cppalliance/runvil` are built from that bundle. [crates/build-workshop/README.md](crates/build-workshop/README.md) describes both commands.

## What this workspace pins

Workshop uses the following libraries and Plugins:

| Code | Repository | Pinned by |
|---|---|---|
| Local dictation, gateway inference, daemon discovery, conversation context, credentials, Plugin loading, file access, prompt inspection, C Plugin contract, and the statically linked bashkit, mcp, std, terminal, and web Plugins | [cppalliance/runvil-core](https://github.com/cppalliance/runvil-core) | commit, in the root `Cargo.toml` |

## Contributing

Pull requests are welcome, and every change must pass the formatting, lint, and test checks that CI runs. [AGENTS.md](AGENTS.md) explains the project's terms and conventions and how to run those checks locally.

To exercise direct chat with a local test provider, run `cargo nextest run --locked -p workshop-server --test it --run-ignored all --no-tests fail -E 'test(chat_gate::)'`. The fixture supplies its own model responses and test credentials.

## License

Runvil Workshop is distributed under the [Boost Software License 1.0](LICENSE).
