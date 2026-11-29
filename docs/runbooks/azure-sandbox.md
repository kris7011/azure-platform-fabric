# Future Azure sandbox deployment and teardown

Phase 4 supplies an offline review workflow. All provider steps below require new authorization for the specific tenant, subscription and operation. Record the approvers and the change ticket before any provider interaction.

## Prerequisites

1. Have the organization identify an existing designated sandbox subscription. Review billing owner, cost bounds and provider registration. Use a dedicated workload group and a separate network group. Verify that the subscription cannot affect production through peering, inherited assignments or shared automation credentials.
2. Confirm target ID, resource ownership, region, quotas, address reservation, private DNS, named principals, effective RBAC, licenses and PIM availability. Review applicable management group policies and identity approvals. Pre-create scoped groups using an approved bootstrap change.
3. Keep artifact bytes under immutable storage with digest verification and retain the reviewed plan. Use approval and protected branch controls on the deployment workflow. Enforce workload, subscriptions, scope and artifact binding in the execution environment. Give the temporary identity only the necessary role at each scope.
4. Obtain new authorization for live ARM what-if. Record the exact deployment scope, template/parameter digests, identity, provider response and time. Investigate unknown results, policy denials or unexpected destructive changes. Require a distinct apply authorization referencing the fresh reviewed what-if, and stop on stale workload or changed artifacts.
5. After separately authorized apply, record deployment IDs, audit activity, private DNS and Blob access results, and the actual Azure resource inventory. Reconcile partial effects before retrying. [ARM what-if review](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-what-if)

## Teardown and recovery

Inventory resource IDs and their owner tags from the approved deployment record. Confirm data retention and legal-hold obligations and export diagnostics. Obtain explicit teardown authorization and confirm the exact sandbox target. Disable future deployment triggers and ensure no reconciliation loop can recreate resources.

Remove private endpoint attachments and the dedicated workload resources as an approved change. Verify the resulting DNS records and attachments since shared DNS and the sandbox spoke may serve other workloads. A sandbox network, resource group, subscription placement or shared role requires separate ownership and impact review before removal. Check for locks and dependencies and confirm all owned resources and role assignments are accounted for before declaring teardown complete. Revoke the workload's federated credential when its use ends, and retain billing and activity evidence.

After a partial or failed operation, capture deployment operations and correlation IDs, compare provider inventory with the sealed plan, and obtain new authority before retry or compensation. If removal of a data resource is unsafe, isolate access and escalate to the data owner. [Resource group deletion behavior](https://learn.microsoft.com/en-us/azure/azure-resource-manager/management/delete-resource-group) · [Deployment operations](https://learn.microsoft.com/en-us/azure/azure-resource-manager/templates/deployment-history)
