# workshop-agents

Manages in-memory chat session state, ordered transcripts, command queues, and live delta broadcasts across active conversations. Inference execution and socket transport stay in the server and turn crates, leaving this crate on third-party dependencies alone. Streaming previews and transient failures travel on separate broadcast channels from durable transcript entries. Socket disconnects leave conversations alive until their driver ends.
