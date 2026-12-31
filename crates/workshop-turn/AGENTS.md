# workshop-turn

Drives a single direct-inference chat turn across model rounds, tool batch execution, and context compaction. Tool loading stays in the tools crate and session lifetime stays in the server. Only completed model replies authorize tool calls, which execute in reply order and record every result into history. Context overflow delegates pruning and summarization before retrying with the compacted conversation.
