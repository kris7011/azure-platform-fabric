# Declarative workload intent

## Manifest contract

`platform.fabric/v1` accepts kind `Workload`. All fields in the sample are required. Name and owner follow the catalog slug rules of 1–63 ASCII lowercase letters or digits, with single hyphens between segments. The environment is `development`, `staging`, or `production`. It records intent for a workload. Environment labels have no deployment side effects.

```yaml
apiVersion: platform.fabric/v1
kind: Workload
metadata:
  name: synthetic-ledger
  owner: demo-ledger-team
spec:
  environment: development
```

The API accepts one UTF-8 YAML document up to 4,096 bytes. It accepts block and flow mappings up to two levels deep and consumes at most 40 parser events. It treats plain and quoted scalars as text, with empty values and plain YAML null markers rejected. Block scalars, sequences, anchors, aliases, and explicit node tags fail validation. Unknown fields and duplicate keys, including keys equivalent after decoding escapes, also fail validation. The schema has no fields for arbitrary commands, resource definitions, or secrets. [Valid manifest](../examples/workloads/ledger.yaml) · [Invalid duplicate-key example](../examples/workloads/invalid-duplicate-owner.yaml)

## HTTP contract

| Operation | Endpoint | Request | Success |
| --- | --- | --- | --- |
| Register a workload | `POST /v1/workloads` | `application/json` with `{"name":"…","owner":"…"}` | `201`, catalog JSON and `Location` pointing to the record |
| Read the catalog | `GET /v1/workloads/{name}` | — | `200`, `{"name":"…","owner":"…"}` |
| Submit a manifest | `POST /v1/workload-manifests` | `application/yaml` and `X-Command-Id` | `201`, manifest JSON and `Location` pointing to the manifest |
| Read a manifest | `GET /v1/workloads/{name}/manifest` | — | `200`, manifest JSON |
| Attach or replace a manifest | `PUT /v1/workloads/{name}/manifest` | `application/yaml`, `X-Command-Id` and `X-Expected-Stream-Version` | `200`, manifest JSON |
| Read event history | `GET /v1/workloads/{name}/events` | Optional `after_version` and `limit` | `200`, history page JSON |

Send the bare YAML media type `application/yaml`. POST creates a new stream and implies expected version `0`. PUT requires a positive decimal expected version, a matching `metadata.name`, and an existing workload. PUT can attach the first manifest to a JSON-registered workload, whose initial version is `1`. Replacing a manifest may update the owner and environment. Every accepted new command appends one event, even if the requested fields equal the current state.

Send one hyphenated, non-nil UUID in `X-Command-Id` on manifest writes. A successful command binds its ID globally to the operation, workload, validated owner and environment, and expected version. Equivalent YAML field order, quoting, and comments share the same canonical intent. A retry of the same command returns its original status, body and `Location` if applicable, with `Idempotency-Replayed: true`, even if later updates have committed. The first response carries `Idempotency-Replayed: false`. Change the ID when submitting revised intent or a new expected version. Failed commands leave the ID available for a retry. Legacy JSON registration retains `409 workload_exists` on duplicate name and generates its command ID internally.

Manifest write and read responses carry `Content-Type: application/json` and this shape.

```json
{
  "stream_version": 2,
  "manifest": {
    "apiVersion": "platform.fabric/v1",
    "kind": "Workload",
    "metadata": {"name": "synthetic-ledger", "owner": "demo-ledger-team"},
    "spec": {"environment": "staging"}
  }
}
```

History is ordered by ascending stream version. `after_version` is an exclusive cursor that defaults to `0`. `limit` defaults to `20` and accepts `1` through `50`. Use `next_after_version` as the next `after_version` when it is present. A `null` cursor indicates the end as of that query. A later request may see new events, and a cursor beyond the current stream returns an empty page.

```json
{
  "events": [
    {
      "event_id": "529c4a49-a81d-4f89-8ee5-012b05260ba8",
      "stream_id": "synthetic-ledger",
      "stream_version": 2,
      "event_type": "WorkloadManifestUpdated",
      "event_schema_version": 1,
      "timestamp_unix_ms": 1795867200000,
      "command_id": "aea2f90c-3357-47e1-a27d-b9f846763004",
      "correlation_id": "688cf8b3-4c30-4194-ac19-e84a8c105ea6",
      "payload": {"owner": "demo-ledger-team", "environment": "staging"}
    }
  ],
  "next_after_version": null
}
```

`WorkloadRegistered` payloads contain `owner`. `WorkloadManifestSubmitted` and `WorkloadManifestUpdated` payloads contain `owner` and `environment`. All emitted event schemas are version `1`. Timestamps are Unix milliseconds. Imported events have timestamp `0` to indicate an unknown registration time. Stream version is the order of record.

All requests retain the Phase 1 `X-Correlation-Id` contract. The history stores the original command's correlation ID. Retries use the retry's own correlation ID in HTTP responses and logs. Errors use `{"error":{"code":"…","message":"…","correlation_id":"…"}}`.

| Status | Common codes | Resolution |
| --- | --- | --- |
| `400` | `invalid_manifest`, `invalid_command_id`, `invalid_expected_version`, `invalid_event_page`, `invalid_json` | Correct the YAML structure, headers, query parameters, or JSON. |
| `404` | `workload_not_found`, `manifest_not_found` | Create the workload or attach its first manifest. |
| `409` | `workload_exists`, `stale_stream_version`, `command_id_conflict` | Read current state for a fresh command, or use the original request and ID when retrying. |
| `413` | `payload_too_large` | Keep the request within 4,096 bytes. |
| `415` | `unsupported_media_type` | Send `application/yaml` for a manifest or `application/json` for JSON registration. |
| `422` | `invalid_name`, `invalid_owner`, `invalid_environment`, `unsupported_manifest_version`, `unsupported_manifest_kind`, `manifest_name_mismatch` | Use supported values and match the URL slug on PUT. |
| `500` | `internal_error` | Correlate the request with service logs. |
| `503` | `not_ready` | The PostgreSQL readiness probe could not complete. |

`route_not_found` and `method_not_allowed` continue to apply to unmatched paths and unsupported methods.

## Bash walkthrough

Start Compose using the README. This walkthrough uses the example's fixed name on a fresh catalog. `node scripts/phase2-demo.mjs` generates a unique name for repeated runs.

```bash
base=http://127.0.0.1:8080
workload="$base/v1/workloads/synthetic-ledger"
submit=$(node -p 'require("node:crypto").randomUUID()')
update=$(node -p 'require("node:crypto").randomUUID()')
stale=$(node -p 'require("node:crypto").randomUUID()')

curl -i -H 'Content-Type: application/yaml' -H "X-Command-Id: $submit" \
  --data-binary @examples/workloads/ledger.yaml "$base/v1/workload-manifests"
curl -fsS "$workload"
curl -fsS "$workload/manifest"
curl -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $update" \
  -H 'X-Expected-Stream-Version: 1' --data-binary @examples/workloads/ledger-staging.yaml "$workload/manifest"
curl -fsS "$workload/events?limit=1"
curl -fsS "$workload/events?limit=1&after_version=1"
curl -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $stale" \
  -H 'X-Expected-Stream-Version: 1' --data-binary @examples/workloads/ledger.yaml "$workload/manifest"
curl -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $update" \
  -H 'X-Expected-Stream-Version: 1' --data-binary @examples/workloads/ledger-staging.yaml "$workload/manifest"
docker compose exec -T api platform-api rebuild-projection
curl -fsS "$workload/manifest"
```

## PowerShell walkthrough

```powershell
$base = 'http://127.0.0.1:8080'
$workload = "$base/v1/workloads/synthetic-ledger"
$submit = [Guid]::NewGuid()
$update = [Guid]::NewGuid()
$stale = [Guid]::NewGuid()

curl.exe -i -H 'Content-Type: application/yaml' -H "X-Command-Id: $submit" `
    --data-binary '@examples/workloads/ledger.yaml' "$base/v1/workload-manifests"
Invoke-RestMethod $workload
Invoke-RestMethod "$workload/manifest"
curl.exe -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $update" `
    -H 'X-Expected-Stream-Version: 1' --data-binary '@examples/workloads/ledger-staging.yaml' "$workload/manifest"
Invoke-RestMethod "$workload/events?limit=1"
Invoke-RestMethod "$workload/events?limit=1&after_version=1"
curl.exe -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $stale" `
    -H 'X-Expected-Stream-Version: 1' --data-binary '@examples/workloads/ledger.yaml' "$workload/manifest"
curl.exe -i -X PUT -H 'Content-Type: application/yaml' -H "X-Command-Id: $update" `
    -H 'X-Expected-Stream-Version: 1' --data-binary '@examples/workloads/ledger-staging.yaml' "$workload/manifest"
docker compose exec -T api platform-api rebuild-projection
Invoke-RestMethod "$workload/manifest"
```

The fresh stale update returns `409 stale_stream_version`. The retry retains the accepted update's version `2` and carries `Idempotency-Replayed: true`. The final GET returns staging at version `2` after the rebuild.

## Upgrade and recovery

1. Stop all Phase 1 API processes and take a PostgreSQL backup that includes the catalog and `_sqlx_migrations`. Keep the existing volume and credentials.
2. Start the Phase 2 API. SQLx applies migration `0002` in a transaction before the HTTP listener opens. The migration locks `workloads`, backfills one registration event, receipt and projection row per legacy workload, then drops the old table. On a fresh database, `0001` creates an empty catalog and `0002` upgrades it. SQLx records the successful version and verifies migration checksums on subsequent starts.
3. Confirm readiness, look up an existing workload by name, and inspect the first history event. The synthetic event, command, and correlation identifiers are deterministic, derived from purpose-specific SHA-256 digests over the workload name and encoded as UUIDv8. Names and owners are preserved, and imported workloads initially have no manifest.

If the migration fails, PostgreSQL rolls back the transaction and SQLx leaves the version pending. Resolve the startup error before retrying. Downgrading to Phase 1 requires restoring the pre-upgrade database backup. Preserve a separate copy of the upgraded database if you need to reconcile writes made after cutover.

Rebuild an initialized database with `docker compose exec -T api platform-api rebuild-projection`, or point `DATABASE_URL` at the intended local database and run `cargo run --locked -p platform-api -- rebuild-projection`. The command replaces the projection in one transaction and logs the number of rebuilt workloads at the default `info` level. Reads continue to see a committed projection. Commands wait while the rebuild holds the event-table lock. If an event cannot be decoded or applied, the command exits nonzero and preserves the prior projection. Preserve the database and investigate with a reader that understands the event schema. [Projection consistency and locking](adr/0008-synchronous-projections-and-replay.md)
