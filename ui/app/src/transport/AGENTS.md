# transport

Owns HTTP JSON requests, workbench and agent-session sockets, wire frame decoding, error catalog translation, and server-backed UI state storage. Feature state machines belong to sibling areas, the realtime dictation audio socket belongs to `stt/`, and native desktop bridges belong to `shell/`. Requests, caches, and subscriptions bind to the active session and retire cleanly on disconnect.
