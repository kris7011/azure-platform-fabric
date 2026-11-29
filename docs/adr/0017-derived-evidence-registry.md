# ADR 0017 — Keep a content-addressed evidence registry beside source records

**Status** Accepted

## Decision

Store evidence in one append-only table with an identity derived from kind and source ID, exact content bytes and two digests. Write it in the transaction of each governed operation. Collect events and worker receipts later from their own tables. Derive the source classification from the kind and reject `provider_observed` in the database. Export a stable cut as JSON Lines with a trailer digest and provide an independent verifier.

## Alternatives

A hash chain over all rows would serialize every writer and still be recomputable by a database owner. Writing evidence from the worker and command paths would change their transactions and upgrade order. Event sourcing the governance records themselves would duplicate the stream model for records that never change. External immutable storage would add a service that local development does not have.

## Consequences

Each record names its source, so a reviewer can compare both. Existing evidence is not compared with its source automatically. Completeness of events and receipts is as of the last collection. The digests detect modification without resealing and give no protection against a privileged administrator. [Evidence model](../audit-evidence.md)
