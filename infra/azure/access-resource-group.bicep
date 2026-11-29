@description('Object ID of the environment network administrators group.')
@minLength(36)
@maxLength(36)
param networkGroupId string

var networkContributor = '4d97b98b-1d4f-4787-a291-c67834d212e7'

resource assignment 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(resourceGroup().id, networkGroupId, networkContributor)
  properties: {
    principalId: networkGroupId
    principalType: 'Group'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', networkContributor)
  }
}

output assignmentId string = assignment.id
