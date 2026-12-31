# agent

Owns the sidebar agent panel, conversation session state, model selection integration, markdown transcript rendering, and tool-call inspection rows. Rich text input editing lives in `chatbox/`, and wire sockets live in `transport/`. Every thinking block and tool call must remain inspectable by expanding inline to full inputs, outputs, and errors or jumping to its target file. Thinking blocks and exploration calls start collapsed and accumulate into expandable summary groups.
