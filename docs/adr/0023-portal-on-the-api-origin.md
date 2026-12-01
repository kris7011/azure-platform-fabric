# ADR 0023 — Serve the portal from the API's origin

**Status** Accepted

## Context

The portal is the first browser client. Trusted-local mode has no credential, so any web page that a developer visits could send requests to the loopback port. Entra mode needs a token, and no identity provider is available locally.

## Decision

Build a static React application and serve it from the API under `/portal`, from an in-memory map that is filled at startup. Browser and API share one origin, so the API sends no CORS header. Requests that a browser marks as coming from another origin are refused before authentication. In trusted-local mode the `Host` must be an address or a name that public DNS cannot point at this host, which stops DNS rebinding. In Entra mode the user supplies a token that the portal keeps in memory. A content security policy allows only the portal's own files and blocks inline code and framing.

## Alternatives

A separate web server or Node process needs another image, another port and either CORS or a proxy. Embedding the build into the binary would make every Rust build depend on Node. MSAL with a redirect flow is the right choice for a real tenant and cannot be verified without one. A cookie session would need server state and CSRF tokens. Keeping the token in browser storage would survive a reload and would also be readable by any script that gets past the policy.

## Consequences

Clients outside a browser are unaffected unless they send `Origin`, `Sec-Fetch-Site` or a public `Host` to a trusted-local instance. Such requests now receive `403 origin_not_allowed`. A reload asks for the token again. Changing the portal needs an API restart, because files are read once. [Developer portal](../developer-portal.md)
