param environment string
param pipelinePrincipalId string

var attachmentRole = guid(subscription().id, 'fabric-private-link-attachment-v1')
var roleDefinitionId = subscriptionResourceId('Microsoft.Authorization/roleDefinitions', attachmentRole)

resource spoke 'Microsoft.Network/virtualNetworks@2024-05-01' existing = {
  name: 'vnet-fabric-${environment}'
}

resource subnet 'Microsoft.Network/virtualNetworks/subnets@2024-05-01' existing = {
  parent: spoke
  name: 'private-endpoints'
}

resource zone 'Microsoft.Network/privateDnsZones@2024-06-01' existing = {
  name: 'privatelink.blob.${az.environment().suffixes.storage}'
}

resource subnetAssignment 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: subnet
  name: guid(subnet.id, pipelinePrincipalId, attachmentRole)
  properties: {
    principalId: pipelinePrincipalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: roleDefinitionId
  }
}

resource zoneAssignment 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: zone
  name: guid(zone.id, pipelinePrincipalId, attachmentRole)
  properties: {
    principalId: pipelinePrincipalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: roleDefinitionId
  }
}

output assignmentIds array = [subnetAssignment.id, zoneAssignment.id]
