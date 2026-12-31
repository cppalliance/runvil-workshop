# workshop-registry

Provides sealed self-registration collections for routes, background tasks, typed state handles, and push channels so server subsystems decouple from one another. Concrete subsystem implementations live in higher tiers, leaving wire frame definitions as this crate's sole internal dependency. Unregistered optional slots degrade gracefully as no-ops while boot composition requires expected handles explicitly. Dropping a registration guard immediately deregisters its contribution.
