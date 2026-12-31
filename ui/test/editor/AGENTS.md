# editor

Exercises mounted code-editor panels, document loading, save timeouts, concurrent save races, conflict modals, Save As flows, settings, and commands against simulated DOM views. Pure closed-editor stack logic lives in `unit/editor/`. Save race suites verify that stale revision tokens open explicit conflict choices rather than overwriting newer contents.
