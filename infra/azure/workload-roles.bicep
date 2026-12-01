targetScope = 'subscription'

var workloadRoleName = guid(subscription().id, 'fabric-workload-deployer-v1')
var attachmentRoleName = guid(subscription().id, 'fabric-private-link-attachment-v1')

resource workload 'Microsoft.Authorization/roleDefinitions@2022-04-01' = {
  name: workloadRoleName
  properties: {
    roleName: 'Fabric workload deployer (${subscription().subscriptionId})'
    description: 'Deploy the Phase 4 workload graph within an assigned workload resource group.'
    type: 'CustomRole'
    assignableScopes: [subscription().id]
    permissions: [{
      actions: [
        'Microsoft.Resources/subscriptions/resourceGroups/read'
        'Microsoft.Resources/deployments/read'
        'Microsoft.Resources/deployments/write'
        'Microsoft.Resources/deployments/validate/action'
        'Microsoft.Resources/deployments/whatIf/action'
        'Microsoft.Resources/deployments/operations/read'
        'Microsoft.Resources/deployments/operationStatuses/read'
        'Microsoft.Storage/storageAccounts/read'
        'Microsoft.Storage/storageAccounts/write'
        'Microsoft.Storage/storageAccounts/privateEndpointConnectionsApproval/action'
        'Microsoft.Network/privateEndpoints/read'
        'Microsoft.Network/privateEndpoints/write'
        'Microsoft.Network/privateEndpoints/privateDnsZoneGroups/read'
        'Microsoft.Network/privateEndpoints/privateDnsZoneGroups/write'
      ]
      notActions: []
      dataActions: []
      notDataActions: []
    }]
  }
}

resource attachment 'Microsoft.Authorization/roleDefinitions@2022-04-01' = {
  name: attachmentRoleName
  properties: {
    roleName: 'Fabric private link attachment (${subscription().subscriptionId})'
    description: 'Read and join the assigned endpoint subnet and Blob private DNS zone.'
    type: 'CustomRole'
    assignableScopes: [subscription().id]
    permissions: [{
      actions: [
        'Microsoft.Network/virtualNetworks/subnets/read'
        'Microsoft.Network/virtualNetworks/subnets/join/action'
        'Microsoft.Network/privateDnsZones/read'
        'Microsoft.Network/privateDnsZones/join/action'
      ]
      notActions: []
      dataActions: []
      notDataActions: []
    }]
  }
}

output workloadRoleId string = workload.id
output attachmentRoleId string = attachment.id
