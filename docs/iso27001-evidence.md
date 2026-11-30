# ISO/IEC 27001 candidate evidence mapping

This mapping relates selected ISO/IEC 27001:2022 Annex A references to records the platform actually keeps. It is not a certification, a conformity assessment, a statement of applicability or an ISMS. Objectives are short descriptions written for this project and do not reproduce the standard. [ISO/IEC 27001](https://www.iso.org/standard/27001)

The machine-readable mapping is [iso27001-2022.v2.json](../crates/platform-application/src/compliance/iso27001-2022.v2.json). [Version 1](../crates/platform-application/src/compliance/iso27001-2022.v1.json) is kept because earlier reports refer to it. Each entry holds the reference, objective, scope, responsible owner, expected evidence, repository artifacts, collection method and frequency, retention, reviewer, known gaps and implementation status. Owners and reviewers are proposed roles. Retention periods are an organizational decision that this project does not make.

| Area | References | Evidence kinds | Status |
| --- | --- | --- | --- |
| Identity and access | A.5.15, A.5.16, A.5.18, A.8.5 | Plans, approvals, reviews | Partial. Access reviews are planned. |
| Privileged access | A.8.2 | Approvals and exception decisions | Partial |
| Configuration management | A.8.9 | Bundle activations, evaluations | Partial |
| Change management | A.8.32 | Events, receipts, plans, approvals | Partial |
| Logging and monitoring | A.8.15, A.8.16 | Events, receipts | Partial. Local metrics, rules and alerts exist. There is no notification, no log-based detection and no evidence record of an alert. |
| Backup | A.8.13 | Backup and restore verifications | Partial. Logical backups without schedule, off-host copy or retention. |
| Network security | A.8.20, A.8.22 | Evaluations, plans | Partial |
| Cloud service governance | A.5.23 | Bundles, evaluations, cost runs, budgets | Partial |
| Secure development | A.8.25, A.8.29 | Pipeline results outside the registry | Partial |
| Incident readiness | A.5.24 | Recovery drills | Partial. Local exercises and runbooks. |
| Evidence and policy review | A.5.28, A.5.36 | Evaluations, approvals, exceptions, datasets | Partial |

## Version 2

Phase 6 adds A.8.13 and changes A.8.16 and A.5.24 from planned to partial, because local rules, runbooks and recorded exercises now exist. `backup_verification`, `restore_verification` and `recovery_drill` are `local_observed` records of one exercise, entered by the operator who ran it. They show that the exercise happened and what it measured. They do not show that backups run regularly or that a production recovery would succeed. No other control changed. [Recovery evidence](recovery.md#evidence)

## Verification of identifiers

iso.org refused automated access during development, so the identifiers were checked against the ISO/IEC 27001:2022 columns that the EU Agency for Cybersecurity publishes in its NIS2 [mapping table](https://www.enisa.europa.eu/publications/nis2-technical-implementation-guidance) and [guidance](https://www.enisa.europa.eu/sites/default/files/2024-11/Implementation%20guidance%20on%20security%20measures_FOR%20PUBLIC%20CONSULTATION.pdf). References that those sources did not confirm were left out. Check the licensed standard before relying on the mapping.

## Report

`GET /v1/audit/controls` (global `auditor` permission) and `platform-api control-report` build the report from registry counts at a fixed sequence. The same mapping and sequence always give the same report. [Implementation and tests](../crates/platform-application/src/compliance.rs)

| `evidence_availability` | Meaning |
| --- | --- |
| `available` | Every expected kind has at least one record |
| `partial` | Some expected kinds have records |
| `missing` | No expected kind has a record |
| `not_collected` | The control has no registry evidence |

Availability states that records exist. It does not assess their quality, and it never changes `implementation_status` or declares a control satisfied. Every entry lists known gaps. Cost evidence is synthetic and policy evidence is offline, so neither shows the state of a cloud environment. [Evidence model](audit-evidence.md)
