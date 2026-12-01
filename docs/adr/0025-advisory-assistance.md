# ADR 0025 — Assistance is advisory and works without a model

**Status** Accepted

## Decision

The application owns tasks, facts, deterministic rules, the prompt and the validation of answers. A caller names a record, and the API collects it with that caller's own permissions. Deterministic rules answer by default. An operator can configure a model server on the host or a private network through the `TextModel` port. Its answer is used only if it matches a strict structure of plain text, and otherwise it is discarded as a whole and the rules answer, with the reason in the response. Every response says where it came from and that it is not authoritative. No provider has tools, storage or network access of its own.

## Alternatives

Sending the user's question to a hosted model would need a paid key and would send platform data to a third party. Letting a model call tools would make prompt injection a way to act. Repairing partly invalid answers would keep text from a source that already broke the rules. Free-text questions would be more flexible and would make the context, the cost and the injection surface unbounded. Returning an error when the model fails would make an optional component a dependency.

## Consequences

Rules explain known states and cannot answer open questions. A plausible but wrong model answer passes validation, which is why it is labeled and cannot act. Pattern redaction reduces exposure and proves nothing, so documents leave out identities, tenants, subscriptions and parameters. The suggested manifest is three typed fields, cannot rename the workload and goes through the normal submission. The assistance route is not a service level indicator. [Assistance](../assistance.md)
