# UI Workspace

Every browser-side TypeScript and CSS package in Workshop lives as a member directory of this single npm workspace so the portable workbench and its reusable visual and framework layers share one lockfile and toolchain. Each package occupies its own subdirectory; only the workspace manifest and lockfile stay at this root, and Rust build integration stays in `crates/`.

- Reusable workspace packages stay product-agnostic and never import the application package or native desktop bindings.
- Every member declares LF line endings in the repository attributes and typechecks cleanly with TypeScript without emitting artifacts into tracked paths.
- Shared visual primitives own no global timers or document listeners that outlive their mounted elements.
