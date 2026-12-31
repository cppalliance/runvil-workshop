# App Source

Every shipped TypeScript and component stylesheet module in the workbench lives here, organized into vertical feature subdirectories that co-locate state, views, actions, and styles so one feature changes in one place. Only application startup, eager contribution wiring, component token overrides, and ambient module declarations stay at this root; framework-level primitives without product vocabulary move to sibling `ui/` packages.

- Start every handwritten TypeScript file with `// Scope:` naming the single decision it owns and `// Excludes:` naming the neighbor that owns the nearest tempting addition; read both lines before editing.
- Size modules by responsibility: keep one state machine under one owner, split on a second responsibility such as independent focus or cancellation rules, keep coordinator wiring separate from child policy, and keep helpers private until real callers must change together.
- Isolate all native desktop API imports and desktop shell bridges inside `shell/` so sibling feature directories stay browser-portable.
- Co-locate component stylesheets beside their TypeScript modules with the `.ws-` class prefix and kebab-case names.
- Give a feature directory a lazy chunk entry module only when the panel registry loads it on demand; lazy panel code never imports modules from the eager startup composition.
