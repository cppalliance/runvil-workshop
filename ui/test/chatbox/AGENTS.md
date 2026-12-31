# chatbox

Verifies the mounted rich-text chat composer, mention chips, `@` typeahead popups, keyboard submission rules, action button states, and error banners against simulated DOM views. Static import isolation for the component lives at the `unit/` root, and session orchestration lives in `test/agent/`. Suites drive real editor transactions through the component's public props and handle.
