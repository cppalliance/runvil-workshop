# Workshop UI

Shipped workbench source, static icons, pure-Node unit checks, simulated DOM suites, and reusable visual and framework packages live under this single npm workspace so browser code shares one lockfile and toolchain. Feature source, verification trees, and reusable workspace packages occupy subdirectories; only the workspace manifest, lockfile, TypeScript configuration, bundler script, and audio worklet stay at this root, while Rust build integration stays in `crates/`.

- Copy Cursor's desktop workbench for look, layout, wording, and interaction behavior; the agent panel follows Cursor's workspace-sidebar agent rather than standalone or editor-tab variants.
- Keep the client portable across the desktop webview and a plain browser by routing work, filesystem access, and durable state through the server rather than browser storage or unguarded native calls.
- Keep test suites and fixtures outside bundled source paths so test edits never invalidate embedded Rust asset builds.
- Reusable workspace packages stay product-agnostic and never import the workbench source tree or native desktop bindings.
- Every workspace member declares LF line endings in the repository attributes and typechecks cleanly with TypeScript without emitting artifacts into tracked paths.
- Shared visual primitives scope all timers and document listeners to their mounted elements' lifetimes.
