# ADR 0026 — A read-only MCP server in front of the API

**Status** Accepted

## Decision

`platform-mcp` is a separate process that an MCP client starts. It speaks protocol revision 2026-07-28 and, through the official Rust SDK, earlier revisions over standard streams. It offers a fixed list of tools. Each one is a table entry for one API route with typed arguments. It has no database credential, and the boundary check refuses a dependency on the crates that could use one. It acts with one identity, read from a token file, and the API authorizes every call. Identities, tenants, subscriptions and free text of other people are removed from results.

## Alternatives

An HTTP endpoint in the API would open a listener to every local process and page, and would need its own authorization flow. Reading the database directly would be faster and would duplicate authorization. Generating tools from all routes would include the mutating ones. Write tools with confirmation depend on the client to ask, which the server cannot verify. Writing the protocol by hand would avoid a dependency and would have to follow a protocol that replaced its handshake this year.

## Consequences

One server process has one identity, and a client that can start it has that identity's read access. The results go wherever the client sends them, including to a hosted model, so the token should belong to a narrow identity. Rate and concurrency limits protect the API from one client and not from several. Tool text and results are still a prompt injection surface for the client's model. The server can only make sure that there is nothing to abuse. [MCP server](../mcp.md)
