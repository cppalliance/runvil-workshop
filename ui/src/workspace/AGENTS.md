# workspace

Owns the Explorer tree panel, grant-backed folder and drop onboarding, recent files, file creation or rename actions, and portable workspace document commands. Zone mechanics stay in `layout/`, native file dialogs stay in `shell/`, and path confinement stays on the server. Switching workspaces resets client tree state around the server's authoritative grant snapshot.
