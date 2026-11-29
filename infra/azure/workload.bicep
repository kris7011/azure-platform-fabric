targetScope = 'resourceGroup'

@allowed(['westeurope', 'northeurope'])
param location string
@allowed(['development', 'production', 'sandbox'])
param environment string
@minLength(1)
@maxLength(63)
param workload string
@minLength(1)
@maxLength(63)
param owner string
@minLength(3)
@maxLength(24)
param storageAccountName string
@description('Trusted team--workload identifier derived by the planner from recorded ownership.')
@minLength(4)
@maxLength(128)
param costAllocation string

var tags = { environment: environment, workload: workload, owner: owner, costAllocation: costAllocation }
var networkGroup = 'rg-fabric-${environment}-network'

resource spoke 'Microsoft.Network/virtualNetworks@2024-05-01' existing = {
  scope: resourceGroup(networkGroup)
  name: 'vnet-fabric-${environment}'
}

resource endpointsSubnet 'Microsoft.Network/virtualNetworks/subnets@2024-05-01' existing = {
  parent: spoke
  name: 'private-endpoints'
}

resource blobZone 'Microsoft.Network/privateDnsZones@2024-06-01' existing = {
  scope: resourceGroup(networkGroup)
  name: 'privatelink.blob.${az.environment().suffixes.storage}'
}

module storage './modules/private-storage.bicep' = {
  params: {
    location: location
    name: storageAccountName
    tags: tags
    subnetId: endpointsSubnet.id
    zoneId: blobZone.id
  }
}

output storageAccountId string = storage.outputs.storageAccountId
output blobEndpoint string = storage.outputs.blobEndpoint
output privateEndpointId string = storage.outputs.privateEndpointId
