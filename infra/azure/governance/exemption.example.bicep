// Example of a future Azure Policy exemption for one resource group and one policy reference.
// A local platform exception never creates this resource.
targetScope = 'resourceGroup'

param policyAssignmentId string
@description('Exactly one reference ID from the initiative. Broader exemptions need a separate review.')
@minLength(1)
@maxLength(1)
param policyDefinitionReferenceIds array
@description('UTC expiry, yyyy-MM-ddTHH:mm:ssZ. Azure keeps the expired object but stops honoring it.')
@minLength(20)
param expiresOn string
param requestedBy string
param approvedBy string
param localExceptionId string

resource exemption 'Microsoft.Authorization/policyExemptions@2022-07-01-preview' = {
  name: 'fabric-${uniqueString(resourceGroup().id, localExceptionId)}'
  properties: {
    displayName: 'Time-bound Platform Fabric exemption'
    policyAssignmentId: policyAssignmentId
    policyDefinitionReferenceIds: policyDefinitionReferenceIds
    exemptionCategory: 'Waiver'
    expiresOn: expiresOn
    assignmentScopeValidation: 'Default'
    metadata: {
      requestedBy: requestedBy
      approvedBy: approvedBy
      localExceptionId: localExceptionId
    }
  }
}

output exemptionId string = exemption.id
