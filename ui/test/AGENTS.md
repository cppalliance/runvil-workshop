# Integration Tests

Every suite here exercises rendered views, simulated DOM behavior, built bundle chunks, or the booted workbench across feature subdirectories mirroring `src/`, omitting areas covered entirely by pure-Node wire suites and root boot scenarios. Cross-area boot, bundle-splitting, and recovery checks stay at this root alongside shared support in `helpers/` and multi-suite payloads in `fixtures/`, while pure logic checks go to `unit/`.

- Exercise public user actions, DOM state, and wire boundaries rather than reaching into private component fields.
- Assert disposal and listener cleanup so opening and closing panels or dialogs leaves zero leaked subscriptions.
- Keep test stubs and scripted replay data confined to this tree so production bundles never ship test switches.
