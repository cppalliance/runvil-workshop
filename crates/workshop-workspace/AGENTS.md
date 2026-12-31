# workshop-workspace

Enforces grant-confined filesystem tree listing, file reading, conflict-checked saving, and portable workspace document persistence. Native folder pickers belong to the client shell, and account-wide preferences belong to the user-state crate. Every path undergoes lexical validation plus canonical prefix checks against active grants before touching disk. In-memory grants remain authoritative if workspace database persistence degrades.
