# workshop-user-state

Persists account-scoped UI preferences and ephemera as an allow-listed key-value store in the server state directory. Value schemas belong to the client, and workspace-scoped documents belong to the workspace crate. Updates serialize under one mutex and replace the backing store atomically so crashes preserve either the prior or new state. Missing or corrupt files load cleanly as empty state.
