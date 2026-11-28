# ADR 0003 — Use separate health probes and request correlation

**Status** Accepted

## Context

A temporary database outage should remove the API from ready traffic while leaving the process alive. Support needs a way to match client error reports to server logs while protecting request and database details.

## Decision

Expose separate liveness and readiness routes. Use a deadline around the readiness query. Accept one hyphenated UUID for correlation and generate a UUID for all other inputs. Emit JSON request events with method, route template, status, duration and correlation ID. Centralize error status and response mapping. Drain HTTP requests and close the pool on termination.

## Consequences

Operators can distinguish a reachable API from an available database and use a stable request identifier for troubleshooting. A readiness probe uses a connection from the application pool and can fail when that pool is busy. A client-controlled correlation ID is suitable for grouping logs and has no identity or audit authority.
