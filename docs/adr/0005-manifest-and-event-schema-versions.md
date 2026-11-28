# ADR 0005 — Version manifest and event contracts independently

**Status** Accepted

## Context

Manifests are external input. Events must remain readable when transport contracts or storage models evolve.

## Decision

Use `platform.fabric/v1` as the manifest version and persist a separate integer event schema version for every envelope. Decode event kind and schema version before validating the exact JSON payload shape and domain values. Preserve the meaning of existing type/version pairs. A future release that emits a new format must deploy compatible readers or add an explicit conversion for older events. Stop replay if a format is unsupported.

The `saphyr-parser` 0.4.1 dependency is scoped to the API. The project continued publishing parser releases at selection time. It exposes a pure-Rust YAML 1.2 event reader, so the API can enforce depth, token budget, and permitted node types before constructing a schema value. Aliases are never expanded into an object graph. Duplicate keys are checked after scalar decoding. The HTTP body has a separate byte bound. The parser itself receives bounded input and the service suppresses parser-provided input excerpts. [Upstream repository](https://github.com/saphyr-rs/saphyr) · [Crate release](https://crates.io/crates/saphyr-parser/0.4.1)

## Consequences

Serialization lives at transport and persistence boundaries. A JSON receipt stores canonical validated intent using its own `request_version` discriminator. A YAML format change can evolve independently of persisted event or receipt schemas. Replaying older receipts requires preserving the equality semantics of their canonical representations.
