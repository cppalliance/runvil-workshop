# run

Renders the main-zone Run panel for choosing a granted prompt and inspecting its parsed contract rows. Prompt parsing and filesystem confinement stay on the server, while native file pickers stay in `shell/`. Generation counters discard superseded loads so rapid prompt selection and drag-and-drop gestures never paint stale contract rows.
