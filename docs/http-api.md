# HTTP API

Catalog, manifest, execution and assistance routes. Planning, governance, evidence and cost routes need an authenticated principal and are described in [Azure planning](azure-planning.md), [governed approvals](governance-approvals.md), [policy exceptions](policy-exceptions.md), [audit evidence](audit-evidence.md) and [FinOps](finops.md). Trusted-local mode has no access to them.

| Method and path | Success | Behavior |
| --- | --- | --- |
| GET `/health/live` | `200 {"status":"live"}` | Reports that the HTTP process can respond. |
| GET `/health/ready` | `200 {"status":"ready"}` | Executes a bounded PostgreSQL query or returns `503`. |
| POST `/v1/workloads` | `201` | Accepts `name` and `owner` as strings. Returns the stored record and a `Location` header. A duplicate name returns `409`. |
| GET `/v1/workloads/{name}` | `200` | Returns the record by name or `404`. |
| POST `/v1/workload-manifests` | `201` | Creates a workload from YAML with a command ID. |
| GET `/v1/workloads/{name}/manifest` | `200` | Returns the canonical manifest and stream version as JSON. |
| PUT `/v1/workloads/{name}/manifest` | `200` | Attaches or replaces a manifest with a command ID and expected stream version. |
| GET `/v1/workloads/{name}/events` | `200` | Returns an ordered, bounded history page. |
| GET `/v1/workloads/{name}/execution` | `200` | Returns the latest intent's execution state and current local desired state. |
| GET `/v1/workloads/{name}/jobs` | `200` | Lists jobs for the workload in stream-version order. |
| GET `/v1/jobs/{id}` | `200` | Returns state, lease, retry budget, and a sanitized result. |
| GET `/v1/jobs/{id}/attempts` | `200` | Lists the job's durable attempts in generation order. |
| GET `/v1/jobs/dead-letter` | `200` | Lists currently dead-lettered jobs in UUID order. |
| GET `/v1/workload-catalog` | `200` | Lists workloads that the caller may read, in name order. |
| POST `/v1/workload-manifests/validation` | `200` | Validates a manifest like a submission and records nothing. |
| GET `/v1/session` | `200` | Describes the caller's mode, permissions and configured capabilities. |
| POST `/v1/assistance` | `200` | Returns advisory text about a record or a draft. |

Requests that a browser sends from another origin receive `403 origin_not_allowed`. [Request headers, response schemas and error codes of manifests](declarative-intent.md#http-contract) · [Execution responses and cursors](durable-execution.md#http-contract) · [Additions of Phase 7](developer-portal.md#api-additions)

## Input and errors

A name or owner must be 1–63 characters, with lowercase ASCII letters or digits and single hyphens between segments. The owner is a team identifier for catalog metadata. JSON and YAML writes each have a 4 KiB request limit. API errors use the envelope below. Malformed input or unexpected fields return `400`, invalid slugs return `422`, unsupported content types return `415`, and oversized bodies return `413`.

```json
{
  "error": {
    "code": "workload_exists",
    "message": "A workload with this name already exists.",
    "correlation_id": "ba12e504-803e-467f-841a-80f8aeff0c18"
  }
}
```

## Correlation

Send one hyphenated UUID in `X-Correlation-Id` to carry an existing request identifier. The API normalizes UUIDs and generates a fresh UUID when the header is absent, invalid, or repeated. The response header, error body, and request span use the same identifier.
