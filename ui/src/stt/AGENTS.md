# stt

Coordinates realtime microphone capture, the dedicated dictation audio-streaming socket, streaming event decoding, and incremental transcript splicing into registered text targets. Workbench and agent sockets stay in `transport/`, and text editors own their own undo history and DOM structure. Interim splices and rollbacks stay transient while committed speech forms clean undo steps without corrupting surrounding edits.
