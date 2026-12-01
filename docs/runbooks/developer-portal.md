# Developer portal, assistance and MCP

## The portal does not open

1. `404 route_not_found` at `/portal/` means that `PORTAL_DIR` is not set. Start the stack with `compose.portal.yaml`.
2. If Compose reports a missing bind source, run `npm run build --prefix portal`.
3. `PORTAL_DIR must contain a built portal` in the API log means that the directory has no `index.html`, an unknown file type, a link or more than 8 MiB. Build it again and mount only `portal/dist`.
4. A blank page with policy violations in the browser console usually means that a file was changed after the build. Build again and restart the API.

## The portal reports an error

| Message | Check |
| --- | --- |
| Platform unavailable in the header | `/health/ready`, then [database outage](database-outage.md) |
| Platform error with `internal_error` | Search the API log for the correlation ID, then [API incidents](api-incidents.md) |
| Unexpected answer | Portal and API come from different commits, or a proxy answered |
| `origin_not_allowed` | The page was opened through another host name or port than the API's, or through a proxy that changes `Host`. Use the loopback address. |
| The token was rejected | It expired, or its identity is not in `API_AUTH_CONFIG` |
| The result is unknown | Use *Retry submission*. Do not submit a copy, because a copy has another command ID. If the page was closed, read the workload's history first. |

## Assistance answers with rules although a model is configured

Read `degraded` in the answer. `timeout` and `unavailable` point to the model server. `invalid_answer` means that the model did not keep to the structure, which is common for small models. `busy` means that two requests are in progress. Set `ASSISTANCE_MODE=rules` to stop using the model. Nothing else depends on it.

## An MCP client shows no tools or only errors

1. Start the server by hand and send one line. It must answer on standard output.

   ```bash
   echo '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}' | target/release/platform-mcp
   ```

2. Read the audit lines on standard error. `api_unavailable` means a wrong `FABRIC_API_URL`, `token_unavailable` an unusable token file and `authentication_required` an expired token.
3. Follow the correlation ID of a call into the API log.

## A token or an MCP client may be compromised

Remove the identity from `API_AUTH_CONFIG` and restart the API. Tokens cannot be revoked one by one, so a shorter lifetime limits the damage. Delete the token file, stop the client and search the API log for the correlation IDs in the MCP audit log to see what was read. Nothing can have been changed through MCP.

## Resources of an interrupted drill

`phase7-demo.mjs` removes its resources after success, failure and Ctrl+C. After a killed process, list what is left and remove only what carries the run's name.

```bash
docker ps --all --filter label=fabric.run --format '{{.Names}} {{.Status}}'
docker rm --force --volumes fabric-phase7-<run>
```
