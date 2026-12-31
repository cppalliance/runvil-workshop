# Unit Checks

Every test here runs directly in plain Node without a simulated DOM, browser globals, or a built bundle so state logic and static invariants verify in milliseconds. Area-specific state and wire-fixture suites mirror `src/` while DOM-only areas omit a folder here; repository-wide guards stay at this root, and rendered or bundled checks go to `test/`.

- Drive state machines, decoders, and retry clocks in memory without building Rust or bundling TypeScript.
- Pair every static boundary or convention guard with an explicit negative case proving a forbidden input fails.
- Keep feature-private test inputs beside the suite that reads them rather than creating shared helpers for single callers.
