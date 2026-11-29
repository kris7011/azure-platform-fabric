targetScope = 'managementGroup'

@description('Object ID of a group responsible for read-only infrastructure inspection.')
@minLength(36)
@maxLength(36)
param inspectionGroupId string

var reader = 'acdd72a7-3385-48ef-bd42-f606fba81ae7'

resource assignment 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(managementGroup().id, inspectionGroupId, reader)
  properties: {
    principalId: inspectionGroupId
    principalType: 'Group'
    roleDefinitionId: tenantResourceId('Microsoft.Authorization/roleDefinitions', reader)
  }
}

output assignmentId string = assignment.id
