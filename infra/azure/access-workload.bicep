targetScope = 'resourceGroup'

@allowed(['development', 'production', 'sandbox'])
param environment string
@minLength(36)
@maxLength(36)
@description('Service principal object ID of one environment deployment identity.')
param pipelinePrincipalId string

var workloadRole = guid(subscription().id, 'fabric-workload-deployer-v1')

resource assignment 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(resourceGroup().id, pipelinePrincipalId, workloadRole)
  properties: {
    principalId: pipelinePrincipalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', workloadRole)
  }
}

module attachment './modules/attachment-access.bicep' = {
  scope: resourceGroup('rg-fabric-${environment}-network')
  params: { environment: environment, pipelinePrincipalId: pipelinePrincipalId }
}

output workloadAssignmentId string = assignment.id
output networkAttachmentAssignmentIds array = attachment.outputs.assignmentIds
