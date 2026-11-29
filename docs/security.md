# Security boundaries

Compose explicitly chooses trusted-local mode and publishes the API on host loopback. Anyone with access to that port can use the legacy catalog and execution API. The optional database overlay publishes PostgreSQL on loopback. Use generated database passwords and synthetic workload metadata. Entra mode separately verifies bearer tokens and restricts protected operations by team and permission. [Identity boundary](azure-identity.md)

| Boundary | Implemented behavior | Remaining exposure |
| --- | --- | --- |
| HTTP input | Validated slugs and schemas, 4 KiB body limit, bounded YAML parser, fixed errors, RS256 validation and team permissions in Entra mode. | Shared deployments need TLS, traffic controls and managed key rotation. |
| Storage | Parameterized SQL, schema checks, version and event uniqueness constraints, and atomic event, receipt and projection writes. | The Compose role owns its local database cluster. Local Compose connections use plaintext. Shared usage requires separate migration, append, read and replay privileges, encryption and access controls. A privileged database user can alter history. |
| History and rebuild | History requires a valid workload slug and is capped at 50 events per response. The rebuild runs as a local CLI with database access and can temporarily block writes. | History exposes owners, environments and identifiers to local API callers. Correlation and command IDs carry no audit identity. Retention and tamper evidence are future design decisions. |
| Local execution | Workers use validated database configuration and a private Compose network. Lease fencing gates acknowledgements. Execution reads are paged and errors expose fixed classifications. Requeue and reconciliation require local CLI and database access. | A privileged local database operator can modify queue state. Give operators a separate role before shared deployment. Worker IDs and attempt history are visible to local API callers. |
| Credentials | Local passwords are generated out of band. The ignored `.env` file stays out of Git and the Docker context. | Local operators can inspect container environment variables. Use quiet Compose validation to avoid printing the connection URL. |
| Logging | Correlation IDs are UUIDs. Application JSON logs use route templates and omit bodies, event payloads, raw paths and database error details. Manifest errors use fixed messages. The subscriber allows only platform tracing targets. | Caller-provided identifiers can be reused. Request logs provide troubleshooting context and require access controls in shared environments. |
| Container and CI | API and worker run as non-root with dropped capabilities. Runtime and PostgreSQL image builds apply Debian package updates. CI uses read-only checkout access and disposable PostgreSQL. | Rebuilding a cached layer can reuse older packages. Base image packages and bundled binaries can still carry upstream advisories. The local HTTP surface relies on trusted access to the Docker host. |

Use `DATABASE_URL` only for an intended local or disposable test database. SQLx integration tests create and remove isolated databases on the target PostgreSQL server. Avoid entering live environment credentials in the local repository or CI validation pipeline.

Manifests accept only a workload name, owner and environment in the versioned envelope. Events and receipts keep these validated values for replay and retry. Keep secrets and sensitive workload identifiers out of manifests and back up the database within the local trust boundary. [Manifest parser and event schema decision](adr/0005-manifest-and-event-schema-versions.md)

Phase 3 uses the existing container base images and runtime packages. The worker now receives a generated database credential through the same mechanism as the API. Execution logs contain job, attempt, worker and correlation identifiers plus fixed classifications. The failure demo installs database fixtures only in its isolated stack and removes the stack on exit. The Phase 1 image advisory review records upstream package findings and earlier remediation. [Container advisory review](container-security.md)

The [container security review](container-security.md) records package advisory findings, update decisions, and scope.

## Future Azure operations

Explicit approval is required before any real Azure or Entra operation. Phase 4 stores local approvals for separate what-if and apply operations. It binds the issuing principal and each approval to target, workload revision and artifact digests. PostgreSQL prevents duplicate consumption. A future executor needs independent Azure authorization and a new approval bound to a reviewed provider result. [Approval contract](azure-planning.md)

Offline fixtures exercise Entra-format token authentication. Scoped RBAC templates, a PIM operating model and federated credential examples are available for review. Live policy snapshots and approved deployment records remain future sources of audit evidence. [Azure identity, RBAC, PIM and federation](azure-identity.md)
