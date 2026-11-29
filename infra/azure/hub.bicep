targetScope = 'subscription'

@allowed(['westeurope', 'northeurope'])
param location string
param tags object
param addressPrefix string
param workloadPrefix string
param endpointPrefix string

module group './resource-group.bicep' = {
  params: {
    name: 'rg-fabric-hub'
    location: location
    tags: tags
  }
}

module hub './modules/network.bicep' = {
  scope: resourceGroup('rg-fabric-hub')
  params: {
    name: 'vnet-fabric-hub'
    location: location
    tags: tags
    addressPrefix: addressPrefix
    workloadPrefix: workloadPrefix
    endpointPrefix: endpointPrefix
  }
  dependsOn: [group]
}

output hubVnetId string = hub.outputs.vnetId
