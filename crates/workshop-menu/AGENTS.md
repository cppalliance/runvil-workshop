# workshop-menu

Owns the server-side model selection state, chat-capable model catalog filtering, and retained workbench snapshot broadcasts. Client views render snapshots without deriving readiness locally, and higher feature crates stay out of its dependency graph. Publishing skips lagging subscribers without blocking because every frame carries a complete snapshot. Catalog refreshes keep a still-listed model and otherwise fall back to the first chat-capable entry.
