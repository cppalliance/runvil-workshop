# shell

Owns window chrome, shared window and toolbar chrome controls, zoom, clipboard, toasts, panel dialogs, updater workflows, and every native desktop capability bridge. Server authority, workspace confinement, and wire transport stay in `transport/` and the server. Every native bridge checks runtime availability and degrades cleanly when refused or opened in a plain browser.
