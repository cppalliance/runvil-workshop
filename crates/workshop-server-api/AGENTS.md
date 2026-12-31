# workshop-server-api

Re-exports the exact configuration, lifecycle, and Plugin listing surface that the desktop shell needs to run the Workshop server in-process. All implementation logic, types, and internal subsystem wiring remain inside the server crate. Every item here is a pure re-export so internal server modules stay unreachable from the desktop shell.
