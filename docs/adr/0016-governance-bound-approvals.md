# ADR 0016 — Bind approvals to revalidated governance evidence

**Status** Accepted

## Decision

Activate one policy bundle per database. Require an evaluation when issuing an approval, store a separate governance binding and revalidate the evaluation, findings and exceptions when consuming it. Use the existing stream lock for workload changes, exceptions and consumption, and a shared or exclusive advisory lock for policy activation. Model exceptions as immutable requests with separate append-only decisions, bound to one finding of one plan.

## Alternatives

A configuration flag on each instance would let one misconfigured replica bypass enforcement. Evaluating once at approval would leave a window in which an exception or policy could change. Serializable isolation would also work, at the cost of retries in every use case, while the stream lock already orders the relevant writes. Adding columns to the Phase 4 approval table was rejected to keep historical rows byte-for-byte unchanged.

## Consequences

Approvals from before enforcement keep their record and cannot be consumed under it. Rolling out a new bundle makes instances with the old one refuse approvals until they are replaced. Governed writes of one workload are serialized. A database administrator can still remove the activation row. [Approval gate](../governance-approvals.md)
