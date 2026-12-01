# Engineering review

After Phase 7 the whole repository was reviewed against its own contracts. This document records what was found, what changed and what stays open. It is no penetration test, no certification and no statement of production readiness.

## Method

Every crate, migration, portal module, Bicep template, rule file, script and workflow was read, and each claim in the documentation was compared with the code behind it. A suspicion became a finding only with a failing test, a failing check or a contradiction between a document and the code. Code findings got the failing test first and then the smallest fix. Two could not: the outcomes in finding 9 became testable only when the fix extracted them, and finding 14 is wording. The review was carried out with AI assistance, like the [implementation](PROJECT_WALKTHROUGH.md#ownership). Observations without a defect are listed separately.

| Severity | Meaning here | Found | Fixed |
| --- | --- | ---: | ---: |
| Critical | Loss or corruption of durable state, or a bypass of authorization, governance or fencing | 0 | 0 |
| High | A core guarantee fails under realistic use | 0 | 0 |
| Medium | Wrong or missing behavior that can mislead a user or fail a documented workflow | 5 | 5 |
| Low | Limited, unlikely or cosmetic effect | 10 | 10 |
| Informational | Known limit or recommendation | 8 | Documented |

## Findings and fixes

| # | Severity | Component | Expected | Observed | Fix and evidence |
| --- | --- | --- | --- | --- | --- |
| 1 | Medium | [Manifest editor](../portal/src/features/manifest/ManifestEditor.tsx) | A preview belongs to the text in the editor. | A validation answer that arrived after an edit showed the preview of the earlier text and offered to submit it. The confirmation showed the values that would be sent, so nothing was hidden, but text and preview disagreed. | The answer is compared with the current text. Test: `ignores a validation answer for text that has changed since` |
| 2 | Medium | [Redaction](../crates/platform-application/src/assistance/redaction.rs) | Passwords in connection strings do not reach a model server. | A URL password that contains `:`, `=`, `&`, `/` or `?` passed unchanged, and so did a token that stands alone before the host. | The password ends at the last at sign of the address. More key names and token prefixes. Eleven new cases in `finds_credentials_in_documents_addresses_and_connection_strings` |
| 3 | Medium | [Workload role](../infra/azure/workload-roles.bicep) | The deployment identity can run the documented what-if and deployment. | The role lacked `deployments/validate/action` and `deployments/whatIf/action`, which the [provider documentation](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-what-if) requires. Review of the template cannot show that the rest is sufficient. | Both operations added. [validate-bicep.mjs](../scripts/validate-bicep.mjs) checks them and refuses wildcards, deletions, access grants, key listing and data actions. |
| 4 | Medium | [Portal shell](../portal/src/app/App.tsx) | A failing page leaves the portal usable. | Without an error boundary, one rendering exception removed the whole application. An integer that the contract accepts and no calendar has was enough. | An error boundary contains the page and ends with the next navigation. Test: `that fails leaves the rest of the portal usable` |
| 5 | Medium | [Governance page](../portal/src/features/governance/GovernanceSection.tsx) | Old evidence is not presented as current. | An evaluation of an earlier version kept its *Allowed* badge without a hint. The server rechecks every evaluation, so no approval was affected. | Earlier versions are marked as superseded, and the page says what is rechecked. Test: `marks an evaluation of an earlier version, so an old decision is not read as current` |
| 6 | Low | [Worker storage](../crates/platform-infrastructure/src/postgres/execution.rs) | Conditions that can pass are retried. | A full disk or a lack of memory in PostgreSQL counted as permanent and dead-lettered the job at once. | SQLSTATE class 53 is transient. Test: `only_conditions_that_can_pass_are_transient` |
| 7 | Low | [Assistance route](../crates/platform-api/src/assistance.rs) | An execution is explained by its latest failure. | Only the first 20 attempts were read, so a job that was requeued several times was explained by an old failure. | The newest 20 attempts are read. Test: `an_execution_is_explained_by_its_latest_failure` |
| 8 | Low | [Cost route](../crates/platform-api/src/governance.rs) | Every valid cursor gets an answer. | The largest cursor overflowed, which ended the request in a debug build. A release build wrapped around without effect. | Saturating position. Test: `cost_reports_are_paged_and_never_cross_team_boundaries` |
| 9 | Low | [Local commands](../crates/platform-api/src/admin.rs) | Failures raise an alert and refused input does not. | A storage failure of `record-recovery` counted as rejected, and an invalid `export-evidence` argument as failed. | Outcomes follow the error. Test: `storage_failures_are_never_counted_as_refusals` |
| 10 | Low | [Model answers](../crates/platform-application/src/assistance/model.rs) | Direction-changing and invisible characters are refused, as documented. | U+061C, soft hyphens, line separators, variation selectors and tag characters were accepted. | Covers `Bidi_Control` and `Default_Ignorable_Code_Point`. Test: `malformed_and_unsafe_answers_are_discarded_as_a_whole` |
| 11 | Low | [Catalog](../portal/src/features/catalog/CatalogPage.tsx) | Next moves one page. | A second press while a page loaded used the same cursor again, and the page number no longer matched. | Next waits for the page. Test: `does not skip or repeat a page when Next is pressed while a page loads` |
| 12 | Low | [Costs](../portal/src/features/costs/CostTables.tsx) | The portal claims only what the API said. | An empty list was shown as a missing allocation run, although a run can exist without rows for a scope. | Wording. Test: `does not claim that no allocation ran when a scope has no rows` |
| 13 | Low | [Page titles](../portal/src/app/Shell.tsx) | Each page has a title of its own (WCAG 2.4.2). | Every page had the product name as title. axe cannot detect this. | The heading becomes the title. Test: `names itself in the document title` |
| 14 | Low | [Assistance rules](../crates/platform-application/src/assistance/rules.rs) | Advice names the conditions for using an evaluation. | It said that an evaluation is usable until it expires or the policy changes, and left out that the plan has to be current. | Wording |
| 15 | Low | Documentation | Documents describe the code. | [Azure planning](azure-planning.md) said that no plan list exists, and the status of Phase 7 and the README were out of date. | Corrected. The README was reduced to an overview, and reference material moved to [HTTP API](http-api.md), [configuration](configuration.md) and [development](development.md). |

## Test quality

| Observation | Change |
| --- | --- |
| A component test promised that shown data survives a failed read and checked only that an error appears. | Replaced by two tests that check the data |
| The MCP concurrency limit and cancellation had no test. | Two protocol tests. Both passed at once, so they confirm existing behavior. |
| SQLSTATE classification was covered for one code through a trigger. | A unit test over transient and permanent codes |
| Browser tests ran in Chromium only. | Workflow tests also run in Firefox and WebKit in hosted CI. WebKit applies the page's policy to its own `select` control and reports a violation ([WebKit 327212](https://bugs.webkit.org/show_bug.cgi?id=327212)). The test fixture ignores that one message in that engine, and the policy stays as strict as it was. |
| The role definitions were compiled and not checked for their purpose. | Assertions in the Bicep validation |

32 mutations of the changed code were applied one at a time, 21 in Rust and 11 in TypeScript. The tests noticed 31. The survivor showed that nothing checked where the password of an address ends, and two cases now do. Earlier mutation runs are recorded in the [walkthrough](PROJECT_WALKTHROUGH.md#testing) and were not repeated. An additional 60,000 generated documents were passed through the editor's YAML hints without an exception.

## Examined without a finding

| Area | What was checked |
| --- | --- |
| Commands and events | Receipt claim before the stream lock, one transaction for receipt, event, projection and outbox, expected versions, replay of a claimed command under team restrictions, keyset rebuild under a table lock |
| Execution | Claim, renewal and settlement fenced by owner, generation and database time after the row lock, expiry with `SKIP LOCKED`, monotonic effect, requeue, shutdown drain. The platform claims one idempotent logical effect and not exactly-once delivery. |
| Planning and approvals | Digests over sealed plans, stream lock shared with commands, three distinct principals, single consumption with one clock reading |
| Governance | Closed expression subset, unknown constructs indeterminate, activation as a database fact, revalidation when an approval is issued and used, exceptions bound to one finding of one plan |
| FinOps | Integer arithmetic with checked sums, largest remainder, conservation checked in code and by a constraint, half-open periods, historical ownership |
| Identity | Algorithm, key, issuer, audience, client, version and object checks, no key material from tokens, team and permission on every route, trusted-local mode without governed routes |
| Browser boundary | Origin, fetch metadata and host checks before authentication, strict policy with trusted types, fixed file map, token in memory |
| Parser limits | 4 KiB, 40 YAML events, two levels, no alias, anchor or tag, duplicate keys after unescaping |
| MCP | Twelve read routes, typed arguments, one identity, line, time, rate and concurrency limits, redaction, one audit line |
| Telemetry | Bounded labels, absence treated as unknown in rules, alerts and panels, panics counted as failures, no outcome depends on an export |
| Recovery | Explicit source and target identity, restore only into a new marked database, comparison with the snapshot of the dump |
| CI | Actions pinned by commit, read-only token, no stored credentials, locked dependencies, cleanup on failure |

## Open observations

| Observation | Why it stays |
| --- | --- |
| An unresolved element in a private endpoint's group list is reported as a violation and not as indeterminate. | The rule only audits, and neither result passes as compliant. A correction needs a new evaluator and bundle version, which invalidates existing evaluations. |
| A claim that a shutdown interrupts during its commit waits for its lease and loses one attempt. | No work is lost or repeated. [Documented](durable-execution.md#worker-configuration) |
| A running job without its attempt row, which only direct SQL can create, stops recovery and claims until it is repaired. | Fails closed and raises `FabricWorkerStorageUnavailable`. |
| The API has no request or header deadline, and writers that wait for a rebuild hold their connections. | Loopback boundary. [Documented](security.md) for shared deployments |
| A refusal tells an authenticated caller that another team's workload name exists. | Names are unique across teams. Status codes are part of the contract. |
| Platform base images are pinned by version and not by digest. | Package updates at build time would make a digest misleading. [Documented](security.md) |
| An expired token discards the draft in the editor. | Tokens and data stay in memory by design. |
| The repository has no branch protection and no license file. | Decisions of the repository owner |

## Verification

| Check | Where | Result |
| --- | --- | --- |
| Failing tests before the fixes | Local and hosted | Portal: 6 of 80 failed. Rust: redaction, model answers and SQLSTATE failed. [Hosted run on the test-only commit](https://github.com/kris7011/azure-platform-fabric/actions/runs/46632341696): exactly the two new PostgreSQL tests failed, 59 passed. |
| Format, Clippy, Rust tests without a database, portal types, lint, component tests and build, Bicep | Local on Windows | Passed |
| PostgreSQL suite, container drills, browser tests, PostgreSQL restore | Hosted GitHub Actions on Linux | Run on [pull request #7](https://github.com/kris7011/azure-platform-fabric/pull/7) |
| Docker-based checks on Windows | Not run | The development machine had too little free memory for a container engine. Their last local run was for Phase 7. |

Not verified: Safari on Apple devices, mobile browsers, assistive technology, a real model server, Azure Pipelines, macOS, and everything that needs an Azure subscription or an Entra tenant.
