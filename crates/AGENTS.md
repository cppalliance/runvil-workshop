# Crates

Every Rust package in the workspace lives in its own flat subdirectory here so Cargo enforces explicit dependency boundaries across the server tiers, the desktop shell, and the build tooling. Nothing lives at the root of this directory; shared workspace configuration and dependency pins stay in the repository root manifest.

- Dependencies across the server decomposition flow strictly one way from server to features to services to vocabulary, with peer crates isolated unless mediated through wire types and self-registration slots.
- The desktop shell sits outside the server tiers and reaches the server exclusively through its public re-export facade.
- Every crate opens its root module with an `//! ## Invariants` doc block stating its tier, allowed internal dependencies, and guarantees; single-concept crates may keep implementation in their library root while multi-module crates keep their library root as a pure facade.
- Build-tooling crates stay meta to the product families, depend on zero Workshop crates, and never enter runtime dependency graphs.
