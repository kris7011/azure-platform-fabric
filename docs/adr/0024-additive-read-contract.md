# ADR 0024 — Add reads without changing existing routes

**Status** Accepted

## Context

A portal needs a list of workloads, a validation result before submission, a description of the caller and a list of plans. `GET /v1/workloads` is the conventional path for a list, and an existing contract test pins it to `405` with `Allow: POST`.

## Decision

Add `GET /v1/workload-catalog`, `POST /v1/workload-manifests/validation`, `GET /v1/session`, `GET /v1/landing-zones` and `GET /v1/workloads/{name}/azure-plans`. Reads use ports in the application layer and the existing projection. Validation runs the same parser and domain rules as a submission and records nothing. The session describes permissions and grants none. Migrations are unchanged.

## Alternatives

Using `GET /v1/workloads` would be more conventional and would change a tested response without need. Loading every workload and filtering in the browser would show names of other teams. Validating only in the browser would duplicate domain rules that could then drift. GraphQL would add a second contract for the same data.

## Consequences

Two paths describe workloads. The catalog uses the name as cursor and shows current state, so a page can change between requests. A valid draft can still be refused, because ownership, version and duplicate names are decided in the command transaction. [API contract](../developer-portal.md#api-additions)
