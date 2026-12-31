# transport

Verifies socket state machines, boot frame queues, request timeouts, error catalog mappings, UI storage adapters, and Rust-shared wire fixtures in plain Node. Live HTTP listeners live in Rust server tests, and full-workbench disconnect recovery lives in `test/`. Wire fixture checks pin inbound and outbound frame shapes against server-shared test payloads without starting a browser.
