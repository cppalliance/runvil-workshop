# workshop-support

Supplies shared server vocabulary primitives including crash-safe atomic file replacement, route deadlines, configuration loading, retained broadcast buses, error envelopes, and state-bucket validation. Domain features, routes, and sibling crate dependencies belong to higher tiers. Poisoned mutexes recover their inner value rather than wedging the server process. Atomic writes sync temporary files beside their target before replacement.
