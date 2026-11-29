targetScope = 'tenant'

@minLength(3)
@maxLength(20)
param prefix string
@description('Explicit root management group identifier for the intended tenant.')
param rootGroupId string

type subscriptionPlacement = {
  management: string
  connectivity: string
  identity: string
  development: string
  production: string
  sandbox: string
}
@description('IDs of existing subscriptions. Use a distinct subscription for each leaf.')
param subscriptionIds subscriptionPlacement

resource root 'Microsoft.Management/managementGroups@2023-04-01' existing = {
  name: rootGroupId
}

resource platform 'Microsoft.Management/managementGroups@2023-04-01' = {
  name: '${prefix}-platform'
  properties: {
    displayName: 'Platform'
    details: { parent: { id: root.id } }
  }
}

resource landingZones 'Microsoft.Management/managementGroups@2023-04-01' = {
  name: '${prefix}-landing-zones'
  properties: {
    displayName: 'Landing Zones'
    details: { parent: { id: root.id } }
  }
}

var groups = [
  { name: 'management', label: 'Management', parentId: platform.id, subscriptionId: subscriptionIds.management }
  { name: 'connectivity', label: 'Connectivity', parentId: platform.id, subscriptionId: subscriptionIds.connectivity }
  { name: 'identity', label: 'Identity', parentId: platform.id, subscriptionId: subscriptionIds.identity }
  { name: 'development', label: 'Development', parentId: landingZones.id, subscriptionId: subscriptionIds.development }
  { name: 'production', label: 'Production', parentId: landingZones.id, subscriptionId: subscriptionIds.production }
  { name: 'sandbox', label: 'Sandbox', parentId: root.id, subscriptionId: subscriptionIds.sandbox }
]

resource leaves 'Microsoft.Management/managementGroups@2023-04-01' = [for group in groups: {
  name: '${prefix}-${group.name}'
  properties: {
    displayName: group.label
    details: { parent: { id: group.parentId } }
  }
}]

resource placements 'Microsoft.Management/managementGroups/subscriptions@2020-05-01' = [for (group, i) in groups: {
  parent: leaves[i]
  name: group.subscriptionId
}]

output subscriptionPlacementIds array = [for (group, i) in groups: placements[i].id]
