# Workshop App

This package holds the portable Workshop single-page application, split into subdirectories for shipped source, static icons, pure-Node unit checks, and DOM or bundle integration suites so runtime assets stay separate from fast and full-fidelity verification. Package configuration, bundler scripts, and top-level static entry shells stay at this root, while reusable controls and product-free mechanics belong in sibling `ui/` packages.

- Copy Cursor's desktop workbench for look, layout, wording, and interaction behavior; the agent panel follows Cursor's workspace-sidebar agent rather than standalone or editor-tab variants.
- Keep the client portable across the desktop webview and a plain browser by routing work, filesystem access, and durable state through the server rather than browser storage or unguarded native calls.
- Keep test files and fixtures outside bundled source paths so test edits never invalidate embedded Rust asset builds.
