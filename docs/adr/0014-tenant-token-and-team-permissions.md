# ADR 0014 — Validate tenant tokens and enforce team permissions server-side

**Status** Accepted

Configure the API explicitly for trusted-local access or single-tenant Entra v2 access tokens. The authentication boundary uses jsonwebtoken with AWS-LC for RS256 verification against configured public keys. The application applies server-owned team permissions. Delegated access requires the API scope, while application access requires a configured principal, trusted client and signed application roles. Approval issuance is limited to delegated principals.

An authenticated update must preserve the current stream owner and pass the command transaction's ownership check, including on replay. Trusted-local mode supports existing development workflows and requires separate deployment and database access controls. Fixture keys verify the boundary offline. Live metadata, rotation automation, effective Azure RBAC and federation require separate integration evidence. [Identity configuration](../azure-identity.md)
