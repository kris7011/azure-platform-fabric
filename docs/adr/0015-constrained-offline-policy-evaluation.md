# ADR 0015 — Evaluate compiled artifacts with typed rules and fail closed

**Status** Accepted

## Decision

Evaluate the compiled template and sealed parameters with a small reader and eleven typed Rust rules. Represent every unsupported construct as unresolved or as a structural problem, and block mandatory rules on both. Configure versions, effects and limits through a versioned bundle whose digest includes the evaluator version. Keep the Azure definitions in Bicep and check the mapping between both in CI.

## Alternatives

An ARM interpreter, the Azure Policy JSON language or a general engine such as OPA would cover more cases. Each adds a second language and a larger trusted component, and none reproduces provider evaluation offline. Trusting caller-supplied properties was rejected because it would not evaluate the artifact.

## Consequences

Rules are exhaustive at compile time and easy to test. New template features stay blocked until the reader supports them, and adding a rule needs a code change. The duplicated intent between Rust and Azure Policy is visible and only its identifiers, locations and effects are checked automatically. [Evaluation](../local-governance.md)
