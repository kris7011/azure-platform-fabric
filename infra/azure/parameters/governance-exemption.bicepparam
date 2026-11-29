using '../governance/exemption.example.bicep'

param policyAssignmentId = '/providers/Microsoft.Management/managementGroups/fabric-production/providers/Microsoft.Authorization/policyAssignments/fabric-baseline'
param policyDefinitionReferenceIds = ['storage-shared-key-access']
param expiresOn = '2027-01-31T00:00:00Z'
param requestedBy = '20000000-0000-4000-8000-000000000004'
param approvedBy = '20000000-0000-4000-8000-000000000005'
param localExceptionId = '20000000-0000-4000-8000-000000000006'
