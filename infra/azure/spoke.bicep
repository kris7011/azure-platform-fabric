targetScope = 'subscription'

@allowed(['development', 'production', 'sandbox'])
param environment string
@allowed(['westeurope', 'northeurope'])
param location string
param tags object
param addressPrefix string
param workloadPrefix string
param endpointPrefix string
@description('Connectivity subscription for development and production. Sandbox creates no peering.')
param hubSubscriptionId string

var networkGroup = 'rg-fabric-${environment}-network'
var spokeName = 'vnet-fabric-${environment}'
var connectHub = environment != 'sandbox'

resource hub 'Microsoft.Network/virtualNetworks@2024-05-01' existing = if (connectHub) {
  scope: resourceGroup(hubSubscriptionId, 'rg-fabric-hub')
  name: 'vnet-fabric-hub'
}

module group './resource-group.bicep' = {
  params: { name: networkGroup, location: location, tags: tags }
}

module spoke './modules/network.bicep' = {
  scope: resourceGroup(networkGroup)
  params: {
    name: spokeName
    location: location
    tags: tags
    addressPrefix: addressPrefix
    workloadPrefix: workloadPrefix
    endpointPrefix: endpointPrefix
  }
  dependsOn: [group]
}

module dns './modules/dns.bicep' = {
  scope: resourceGroup(networkGroup)
  params: { vnetId: spoke.outputs.vnetId, tags: tags }
}

module toHub './modules/peering.bicep' = if (connectHub) {
  scope: resourceGroup(networkGroup)
  params: {
    localVnetName: spokeName
    remoteVnetId: hub.id
    peeringName: 'to-hub'
  }
  dependsOn: [spoke]
}

module fromHub './modules/peering.bicep' = if (connectHub) {
  scope: resourceGroup(hubSubscriptionId, 'rg-fabric-hub')
  params: {
    localVnetName: hub.name
    remoteVnetId: spoke.outputs.vnetId
    peeringName: 'to-${environment}'
  }
  dependsOn: [toHub]
}

output spokeVnetId string = spoke.outputs.vnetId
output blobPrivateDnsZoneId string = dns.outputs.zoneId
