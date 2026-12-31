# build-xtask

Enforces repository architecture, dependency boundaries, crate scaffolding, and rulebook hygiene through workspace automation commands and tests. Product behavior and runtime services belong strictly to the server and desktop crates. Every check runs both through Cargo's test runner and on demand through the tidy command. Unreadable manifests and empty directory walks fail closed rather than skipping checks.
