# editor

Implements the code editor panel, text-editing surface, find and go-to-line widgets, dirty tab state, recently closed history, and conflict-checked file saving. Filesystem confinement belongs to `workspace/` and the server, while zone management stays in `layout/`. Saves send the server's revision token and surface a reload-or-overwrite conflict dialog whenever concurrent edits race.
