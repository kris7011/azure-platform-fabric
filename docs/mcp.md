# MCP server

`platform-mcp` lets an MCP client read the platform. It is a local process that the client starts and talks to over standard streams. It opens no port, changes nothing and holds no database credential.

```mermaid
flowchart LR
    Client["MCP client"] -- "JSON-RPC over standard streams" --> Server["platform-mcp"]
    Server -- "HTTP with one bearer token" --> API["API authentication and authorization"]
    API --> Queries["Existing queries"]
    Server -- "One line for each call" --> Audit["Audit log on standard error"]
```

The server implements protocol revision [2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28) with the official Rust SDK `rmcp` 3.12. Clients of earlier revisions can connect with `initialize`. The only capability is tools.

## Tools

Every tool reads one API route. The permission is the one that the API requires. Plans, evaluations and evidence need an instance in Entra mode.

| Tool | Permission | API route |
| --- | --- | --- |
| `get_execution` | `reader` | GET `/v1/workloads/{name}/execution` |
| `get_job_attempts` | `reader` | GET `/v1/jobs/{id}/attempts` |
| `get_manifest` | `reader` | GET `/v1/workloads/{name}/manifest` |
| `get_workload` | `reader` | GET `/v1/workloads/{name}` |
| `list_dead_letters` | `operator` | GET `/v1/jobs/dead-letter` |
| `list_events` | `reader` | GET `/v1/workloads/{name}/events` |
| `list_evidence` | `governance_reader` | GET `/v1/workloads/{name}/evidence` |
| `list_jobs` | `reader` | GET `/v1/workloads/{name}/jobs` |
| `list_plans` | `reader` | GET `/v1/workloads/{name}/azure-plans` |
| `list_policy_evaluations` | `governance_reader` | GET `/v1/workloads/{name}/policy-evaluations` |
| `list_workloads` | `reader` | GET `/v1/workload-catalog` |
| `validate_manifest` | `reader` | POST `/v1/workload-manifests/validation`, which records nothing |

A test compares this table with [the code](../crates/platform-mcp/src/tools.rs). There is no tool for SQL, shell, Azure, submission, approval, evaluation or requeue.

## Connect a client

Build the server with `cargo build --locked --release -p platform-mcp` and add it to the client. Clients that use an `mcpServers` object accept this entry. On Windows the file name is `platform-mcp.exe`.

```json
{
  "mcpServers": {
    "azure-platform-fabric": {
      "command": "/path/to/azure-platform-fabric/target/release/platform-mcp",
      "env": {
        "FABRIC_API_URL": "http://127.0.0.1:8080",
        "FABRIC_API_TOKEN_FILE": "/path/to/a/token/file"
      }
    }
  }
}
```

| Variable | Default | Purpose |
| --- | --- | --- |
| `FABRIC_API_URL` | `http://127.0.0.1:8080` | API on this host or a private network, as `http://host:port` |
| `FABRIC_API_TOKEN_FILE` | unset | File with a bearer token for an instance in Entra mode. It is read for every call, so a renewed token needs no restart. |
| `FABRIC_API_TIMEOUT_MS` | `10000` | 100–60000 ms for one call |

Use a token of an identity that has only the needed read permissions, protect the file with host permissions and keep it out of the client's configuration. A client may send results to a hosted model. Decide whether the platform's data may go there before you connect one.

To try it without a client, run `node scripts/phase7-demo.mjs`, which drives the server in steps 9 to 11.

## Results and errors

A successful call returns `structuredContent` with `tool`, `correlation_id`, `notice` and `data`. The correlation ID is also in the API's log. `data` is the API response without identities, tenants, subscriptions, scopes, worker leases, parameters and text that other people wrote. Those fields contain `[redacted]`.

| Result | Meaning |
| --- | --- |
| JSON-RPC error `-32602` | Unknown tool |
| JSON-RPC error `-32600` | A message that is JSON and no valid request |
| JSON-RPC error `-32022` | Unsupported protocol version |
| `invalid_arguments` | An argument is missing, unknown or invalid. The API was not called. |
| `rate_limited`, `busy` | More than 30 calls at once or two in a second over time, or more than four in progress |
| `api_timeout`, `api_unavailable`, `response_too_large` | The API did not answer in time, cannot be reached or answered with more than 256 KiB |
| `token_unavailable` | The token file is missing, empty, too large or not a token |
| `unexpected_response` | The answer is not from the platform |
| Any other code | The API's own error code, such as `forbidden`, `workload_not_found` or `authentication_required` |

The SDK ignores lines that are not JSON. A line of more than 64 KiB is discarded.

## Security

Arguments are slugs, UUIDs, numbers, an enumeration or a bounded manifest, so none of them can change a path or a query. The API authorizes each call for the token's identity and team. The audit line contains the tool, the outcome, the correlation ID and the duration, and no argument, result or token. A requested name that is not a tool is not repeated.

Recorded text can contain instructions for a model. The server marks results as data and cannot make a client respect that. It limits the damage by having nothing to abuse. A host user who can start the server or read the token file has that identity's access. The results of several calls can be combined by a client, and no limit prevents that. [Decision](adr/0026-read-only-mcp-over-the-api.md) · [Security boundaries](security.md)
