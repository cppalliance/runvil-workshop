# menus

Implements the application menubar, context menus, quick-input picker, command palette providers, and command history. Underlying menu, command, and quick-access registries live in `@workshop/platform`, while domain commands stay in the feature areas that execute them. Menu rendering reads declarative registry items and context keys dynamically rather than hard-wiring feature imports.
