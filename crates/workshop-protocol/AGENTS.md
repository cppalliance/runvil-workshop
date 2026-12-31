# workshop-protocol

Defines the pure data types and serialization shapes for Workshop socket frames and operator agent input frames. Socket I/O, async tasks, clocks, and internal sibling crate dependencies belong to higher tiers. Every wire shape stays synchronous and deterministic so unit and fixture suites can pin both Rust and TypeScript contracts directly.
