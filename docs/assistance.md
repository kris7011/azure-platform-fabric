# Assistance

Assistance explains records and suggests manifest corrections. It is advisory. It cannot submit, approve, evaluate, deploy or change anything, and its answers are never evidence.

## Where answers come from

| `origin` | Meaning |
| --- | --- |
| `deterministic_rules` | Fixed rules in the platform. Equal records produce equal text. This is the default and involves no AI model. |
| `model` | Text of the model server that the operator configured, after validation |

`degraded` names the reason when a configured model was not used: `timeout`, `unavailable`, `busy` or `invalid_answer`. The rules answer in that case. `authoritative` is always false. The automated tests use a scripted server in place of a model and make no statement about the quality of any model.

## Tasks

`POST /v1/assistance` accepts one JSON object. Callers name records and never supply their content, except for a manifest draft.

| Task | Fields | Requires |
| --- | --- | --- |
| `review_manifest` | `manifest` (at most 4096 bytes) | `reader`. The recorded manifest is compared only if the caller may read it. |
| `explain_execution` | `workload` | `reader` for the workload's team |
| `explain_plan` | `workload`, `plan_id` | `reader` in Entra mode, for the current and the recorded owner |
| `explain_findings` | `workload`, `evaluation_id` | `governance_reader` in Entra mode |

```bash
curl --fail -H 'Content-Type: application/json' \
  --data '{"task":"explain_execution","workload":"payments"}' http://127.0.0.1:8080/v1/assistance
```

```json
{
  "origin": "deterministic_rules",
  "degraded": null,
  "authoritative": false,
  "advice": {
    "summary": "The worker applied intent version 1 of payments to the local desired state.",
    "points": [{"kind": "next_step", "text": "No action is needed. Success describes local desired state and no Azure resource."}],
    "suggested_manifest": null
  }
}
```

A suggestion consists of `name`, `owner` and `environment`. The portal copies it into the editor, where it is validated, previewed, confirmed and submitted like any other draft.

## Configuration

| API variable | Default | Values |
| --- | --- | --- |
| `ASSISTANCE_MODE` | `rules` | `disabled`, `rules` or `model` |
| `ASSISTANCE_MODEL_ENDPOINT` | required for `model` | `http://host:port` on the host or a private network. The request goes to `/v1/chat/completions`. |
| `ASSISTANCE_MODEL_NAME` | required for `model` | Model name as the server knows it |
| `ASSISTANCE_MODEL_TIMEOUT_MS` | `10000` | 200–60000 ms |

The adapter follows the Chat Completions format that local servers such as Ollama and llama.cpp implement. It sends no credential. A hosted provider would need its own adapter behind `TextModel`, with TLS, a managed secret and a decision about which data may leave the host. It is not implemented, and no run against a real model has been recorded.

## Boundaries

| Risk | Handling |
| --- | --- |
| Access to foreign records | The API collects records through the same checks as their own routes. A draft that names a workload of another team gets the answer of a name that does not exist. |
| Prompt injection in records | Instructions and data are separate messages, and data is one JSON document. The provider has no tools. Even an answer that follows an injected instruction can only be text. |
| Unsafe output | Strict structure, length limits, no unknown field, no link, markup, backtick, control, invisible or direction-changing character. One violation discards the answer. The portal renders text only. |
| Harmful suggestion | Typed fields that pass the domain rules, for the same workload name, behind the user's own submission |
| Secrets in a draft | Values that look like credentials are replaced before the provider and in its answer. The rules never repeat unvalidated text. Principals, workers, tenants, subscriptions, scopes and parameters are not part of any document. |
| Slow or broken provider | One deadline for the whole exchange, at most 64 KiB, two requests at a time, no retry, no redirect. A client that disconnects ends the request. |
| Logs and telemetry | Task name, whether a model was used, whether it was degraded, and the duration. No content. |

Redaction recognizes key names, token formats, long opaque values and passwords in URLs. A password that is neither named nor formatted, or that contains a space, passes. Redaction recognizes patterns and proves nothing. Keep secrets out of manifests. [Decision](adr/0025-advisory-assistance.md)

## Code

[assistance.rs](../crates/platform-application/src/assistance.rs) defines facts and the `TextModel` port, [rules.rs](../crates/platform-application/src/assistance/rules.rs) the deterministic provider, [model.rs](../crates/platform-application/src/assistance/model.rs) the prompt and the validation, and [redaction.rs](../crates/platform-application/src/assistance/redaction.rs) the patterns. [The adapter](../crates/platform-infrastructure/src/assistance.rs) speaks to the server, and [the route](../crates/platform-api/src/assistance.rs) collects the facts.
