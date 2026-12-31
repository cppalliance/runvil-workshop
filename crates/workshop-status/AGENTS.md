# workshop-status

Broadcasts status-bar updates and busy indicators from server subsystems to connected workbench sessions through a retained non-blocking bus. Feature logic and error handling live in the reporting subsystems while this service crate depends only on vocabulary crates. Slow subscribers skip ahead to the latest retained snapshot so status instrumentation never stalls hot paths.
