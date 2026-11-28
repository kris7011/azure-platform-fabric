# Security boundaries

The trust boundary is a developer machine with local synthetic workload metadata. Compose publishes the API port on host loopback. Anyone with access to that port can read and write through the API. A separate overlay publishes the database on loopback for native development and tests. Use the stack on a trusted local machine and give each local database a generated password.

| Boundary | Implemented behavior | Remaining exposure |
| --- | --- | --- |
| HTTP input | Validated slugs, allowlisted JSON and YAML fields, a 4 KiB body limit, two YAML mapping levels, 40 YAML events, and typed error responses. Aliases, anchors, tags and duplicate keys are rejected. | No identity, authorization, HTTP TLS or rate limiting. The caller supplies the workload owner. |
| Storage | Parameterized SQL, schema checks, version and event uniqueness constraints, and atomic event, receipt and projection writes. | The Compose role owns its local database cluster. Local Compose connections use plaintext. Shared usage requires separate migration, append, read and replay privileges, encryption and access controls. A privileged database user can alter history. |
| History and rebuild | History requires a valid workload slug and is capped at 50 events per response. The rebuild runs as a local CLI with database access and can temporarily block writes. | History exposes owners, environments and identifiers to local API callers. Correlation and command IDs carry no audit identity. Retention and tamper evidence are future design decisions. |
| Credentials | Local passwords are generated out of band. The ignored `.env` file stays out of Git and the Docker context. | Local operators can inspect container environment variables. Use quiet Compose validation to avoid printing the connection URL. |
| Logging | Correlation IDs are UUIDs. Application JSON logs use route templates and omit bodies, event payloads, raw paths and database error details. Manifest errors use fixed messages. The subscriber allows only platform tracing targets. | Caller-provided identifiers can be reused. Request logs provide troubleshooting context and require access controls in shared environments. |
| Container and CI | API and worker run as non-root with dropped capabilities. Runtime and PostgreSQL image builds apply Debian package updates. CI uses read-only checkout access and disposable PostgreSQL. | Rebuilding a cached layer can reuse older packages. Base image packages and bundled binaries can still carry upstream advisories. The local HTTP surface relies on trusted access to the Docker host. |

Use `DATABASE_URL` only for an intended local or disposable test database. SQLx integration tests create and remove isolated databases on the target PostgreSQL server. Avoid entering live environment credentials in the local repository or CI validation pipeline.

Manifests accept only a workload name, owner and environment in the versioned envelope. Events and receipts keep these validated values for replay and retry. Keep secrets and sensitive workload identifiers out of manifests and back up the database within the local trust boundary. [Manifest parser and event schema decision](adr/0005-manifest-and-event-schema-versions.md)

The [container security review](container-security.md) records package advisory findings, update decisions, and scope.

## Future Azure operations

Explicit approval is required before any real operation against Azure or Entra, including live ARM what-if, policy reads, PIM actions and deployments. A future apply should require a distinct approval tied to the reviewed plan digest, tenant, subscription and resource scope. Azure DevOps or GitHub may host the approval workflow, with the authorization boundary attached to the federated execution identity.

Planned controls include Microsoft Entra authentication, scoped Azure RBAC, PIM for human elevation, and workload identity federation for automation. Azure Policy snapshots and approved deployment records are candidate sources of audit evidence. ISO/IEC 27001 control mappings will identify scope, owners, collection frequency, evidence retention and review procedures. Certification depends on the organization's information security management system. [ISO/IEC 27001 Auditing Practices Group note on Annex A](https://committee.iso.org/files/live/sites/jtc1sc27/files/resources/ISO-IECJTC1-SC27-WG1_N3297_Auditing%20Practices%20Note%20-%20Annex%20A.pdf)
