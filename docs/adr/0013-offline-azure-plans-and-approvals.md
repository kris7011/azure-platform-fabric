# ADR 0013 — Seal Azure plans from durable local intent

**Status** Accepted

The Azure planning contract lives beside the existing workload API. It reads the current immutable manifest event and a matching successful local receipt under the workload stream lock. The API loads one trusted compiled workload graph and a typed environment registry at startup. The workload contract, worker and earlier event formats retain their existing semantics.

Plans persist exact parameter bytes and versioned digests, with one stable artifact ID for the same inputs. Creation is idempotent. An approval binds a reviewed plan to one operation and one expiry. A different principal verifies current source and artifacts and consumes the approval atomically. The API handles locally reviewed evidence only. It has no provider execution capability. Future provider evidence needs separate storage, authorization, identity and reconciliation. [Planning contract](../azure-planning.md)
