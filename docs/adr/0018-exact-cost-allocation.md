# ADR 0018 — Allocate synthetic costs with integers and historical evidence

**Status** Accepted

## Decision

Represent money as integer millionths and parse it from decimal strings. Keep every calculation inside one billing month, currency and basis. Attribute direct cost only when the tag, event history and a sealed plan agree. Split shared cost by explicit weights with the largest-remainder method in name order. Store unresolved cost as an explicit category and verify conservation in code and in the database. Import fixtures only through a local command.

## Alternatives

A decimal library would support arbitrary precision. Six digits cover the fixtures, and integers keep the domain free of dependencies and make rounding explicit. PostgreSQL `numeric` aggregation would move allocation rules into SQL. Proportional allocation by usage needs a trustworthy usage signal that does not exist locally. Attributing by the current owner would rewrite the past after each transfer.

## Consequences

Results are reproducible and every unit is traceable. Costs of resources created outside the platform stay unallocated. Amounts with more than six digits are rejected, so a provider import needs its own precision rule. [FinOps model](../finops.md)
