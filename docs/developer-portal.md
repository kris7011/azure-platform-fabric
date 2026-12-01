# Developer portal

The portal is a React and TypeScript application in [portal/](../portal). It uses the public HTTP API and nothing else. The API decides what is valid and allowed, and the portal shows the answer.

![Manifest editor with preview and advisory review](images/portal-manifest.png)

## Start

Build the portal with Node.js 22.12 or later and start the Compose stack with the overlay. Open `http://127.0.0.1:8080/portal/`.

```bash
npm ci --ignore-scripts --prefix portal
npm run build --prefix portal
docker compose -f compose.yaml -f compose.portal.yaml --profile worker up --build --wait
```

Planning, governance, evidence and cost pages need an authenticated instance. One command starts both kinds with seeded synthetic data and writes access tokens for eight synthetic identities to a temporary file. It needs Rust, Node.js and Docker. Ctrl+C stops everything and removes the database container, the tokens and the signing key.

```bash
node scripts/phase7-demo.mjs --serve
```

For development, `npm run dev --prefix portal` serves the portal on `http://127.0.0.1:5173/portal/` and forwards API calls to `FABRIC_API_URL`, by default `http://127.0.0.1:8080`.

| API variable | Default | Purpose |
| --- | --- | --- |
| `PORTAL_DIR` | unset | Directory of the built portal. The API reads at most 200 files and 8 MiB at startup and refuses unknown file types and links. |
| `PORTAL_GRAFANA_URL` | unset | Address for dashboard links, on the host or a private network |

[Assistance settings](assistance.md#configuration)

## Pages

| Page | Shows | Needs |
| --- | --- | --- |
| Workloads | Catalog with owner and environment filters, execution state, intent and desired version | `reader` |
| Register, New manifest | Name registration and manifest submission | `contributor` |
| Workload | Declared intent, local desired state, reconciliation, manifest, event history, execution and jobs | `reader` |
| Plans | Sealed offline plans, plan creation and policy evaluation after confirmation | Entra mode, `reader`, then `planner` or `policy_evaluator` |
| Governance | Evaluations with findings, local exceptions | `governance_reader` |
| Evidence, Audit | Evidence records, candidate control mapping | `governance_reader` for one workload, `auditor` for all |
| Costs | Allocated synthetic costs and budget evaluations | `cost_reader` or `auditor` |
| Operations | Dead letters, attempts, failure classes and the local recovery commands | `operator` |
| Platform | Landing zones, networks, policy rules, role definitions and federation examples | `planner` for the configured targets |
| Observability | Links to Grafana dashboards, traces and runbooks | none |

Approvals, exception decisions, requeue and reconciliation have no page. Approvals and exceptions depend on several separate identities and stay with the API. Requeue and reconciliation are local administrative commands without an HTTP route.

## From draft to recorded intent

1. The editor marks syntax and field problems while you write. These hints help and decide nothing.
2. *Validate with the platform* sends the draft to the API, which applies the rules of a submission and records nothing.
3. The preview compares the recorded manifest with what the API understood. It belongs to the validated text, so an edit removes it and a late answer for earlier text is ignored.
4. *Submit* opens a confirmation. Only then does the portal send the command, with a command ID and, for an update, the version that you saw.
5. A stale version is refused. The draft stays until you load the current version.
6. If no usable answer arrives, the result is unknown. A retry of the same text sends the same command ID, so the platform records it at most once. Changed text gets a new ID.

## Labels

| Label | Meaning |
| --- | --- |
| Planned | A sealed plan or a configured target exists |
| Validated locally | Compiled, linted or checked against its sources offline |
| Simulated locally | The local desired state of the worker, which stands in for provisioning |
| Not deployed | Shown with every plan and landing zone. The platform has no deployed state. |
| Observed locally, Offline evaluation, Synthetic data | The source class of an evidence or cost record |

## Structure

| Folder | Responsibility |
| --- | --- |
| [api/](../portal/src/api) | Contracts that are checked at runtime, one client for all requests, one function for each operation |
| [app/](../portal/src/app) | Connection, access token, session, navigation and routes |
| [features/](../portal/src/features) | One folder for each area. Features use `api` and `components` and share screens where one area appears inside another. |
| [components/](../portal/src/components) | Tables, states, paging, badges, the confirmation dialog and the boundary that contains the failure of one page |

Server state lives in TanStack Query, and everything else is local component state. Zod rejects an answer that does not match the contract, so a changed API becomes a visible error. The `yaml` package provides editor hints without resolving aliases. React Router handles addresses. There is no component library, no state library and no code editor, because a manifest has at most 4 KiB.

## API additions

| Method and path | Permission | Behavior |
| --- | --- | --- |
| GET `/v1/workload-catalog` | `reader` | Workloads in name order. `after`, `limit` 1–50, `owner`, `environment`. Authenticated callers see their own teams. |
| POST `/v1/workload-manifests/validation` | `reader` | Parses and validates a manifest like a submission. Returns the canonical manifest or the submission's error. Records nothing. |
| GET `/v1/session` | any identity | Mode, permissions, teams and configured capabilities of the caller |
| GET `/v1/workloads/{name}/azure-plans` | `reader`, Entra mode | Plans in creation order whose recorded owner is one of the caller's teams. `after` is a position. |
| GET `/v1/landing-zones` | `planner`, Entra mode | Configured targets and networks. `deployed` is always false. |
| POST `/v1/assistance` | depends on the task | [Assistance](assistance.md) |

| Error | Status | Cause |
| --- | --- | --- |
| `invalid_catalog_page` | 400 | Invalid cursor, filter or page size |
| `invalid_assistance_request` | 400 | Unknown task or field |
| `assistance_disabled` | 503 | The operator disabled assistance |
| `origin_not_allowed` | 403 | The request came from another web page or used a public host name in trusted-local mode |

Existing routes, status codes and error codes are unchanged, apart from `origin_not_allowed` for browser requests of other origins. [Decision](adr/0024-additive-read-contract.md)

## Tests

```bash
npm run lint --prefix portal
npm run typecheck --prefix portal
npm test --prefix portal
node scripts/phase7-demo.mjs
```

The component tests replace the network and cover every state of a screen. The [drill](../scripts/phase7-demo.mjs) starts its own PostgreSQL container, two API instances, two workers and the MCP server as native processes on free loopback ports, and runs the browser tests against them. They include concurrent editors, a lost answer, a database outage, foreign pages, axe checks in both color schemes, keyboard use and phone width. Chromium runs all of them and is the local default. `FABRIC_BROWSERS=chromium,firefox,webkit` adds the workflow tests in the other engines, as hosted CI does. The drill removes its container, data volume and temporary files after success, failure and interruption. [Compose check](../scripts/portal-compose-check.mjs) · [Runbook](runbooks/developer-portal.md)

## Limitations

The portal has no sign-in. An Entra deployment needs the authorization code flow with PKCE in front of it, TLS and a token that expires soon. The token is readable by anything that controls the browser. Pages refresh by polling. Automated accessibility checks find a part of all problems and replace no test with assistive technology. Keyboard order, color schemes, axe checks, viewports and the outage are tested in Chromium only. Firefox and WebKit run on Linux in hosted CI, which says nothing about Safari on Apple devices. An expired token ends the session, and a draft in the editor is lost with it. Runbook links point to the main branch on GitHub.
