// Custom policy definitions for the management group that contains the landing zones.
// Compile and review only. The platform has no deployment path for this file.
targetScope = 'managementGroup'

var denyEffect = {
  type: 'String'
  metadata: { displayName: 'Effect' }
  allowedValues: ['Audit', 'Deny', 'Disabled']
  defaultValue: 'Audit'
}

// Expressions inside a policy rule run in Azure Policy. Bicep escapes the leading bracket.
var effect = '[parameters(\'effect\')]'
var storageType = { field: 'type', equals: 'Microsoft.Storage/storageAccounts' }

var tagPolicies = [
  { name: 'require-owner-tag', title: 'Require a workload owner tag', tag: 'owner' }
  { name: 'require-environment-tag', title: 'Require an environment tag', tag: 'environment' }
  { name: 'require-cost-allocation-tag', title: 'Require a cost allocation tag', tag: 'costAllocation' }
]

var storagePolicies = [
  {
    name: 'storage-public-network-access'
    title: 'Storage accounts disable public network access'
    violation: { field: 'Microsoft.Storage/storageAccounts/publicNetworkAccess', notEquals: 'Disabled' }
  }
  {
    name: 'storage-anonymous-blob-access'
    title: 'Storage accounts disallow anonymous Blob access'
    violation: { field: 'Microsoft.Storage/storageAccounts/allowBlobPublicAccess', notEquals: 'false' }
  }
  {
    name: 'storage-shared-key-access'
    title: 'Storage accounts disallow shared key access'
    violation: { field: 'Microsoft.Storage/storageAccounts/allowSharedKeyAccess', notEquals: 'false' }
  }
  {
    name: 'storage-network-default-deny'
    title: 'Storage account network rules deny by default'
    violation: { field: 'Microsoft.Storage/storageAccounts/networkAcls.defaultAction', notEquals: 'Deny' }
  }
  {
    name: 'storage-secure-transport'
    title: 'Storage accounts require HTTPS and TLS 1.2 or later'
    violation: {
      anyOf: [
        { field: 'Microsoft.Storage/storageAccounts/supportsHttpsTrafficOnly', notEquals: 'true' }
        { field: 'Microsoft.Storage/storageAccounts/minimumTlsVersion', notIn: ['TLS1_2', 'TLS1_3'] }
      ]
    }
  }
]

resource allowedLocations 'Microsoft.Authorization/policyDefinitions@2025-01-01' = {
  name: 'fabric-allowed-locations'
  properties: {
    displayName: 'Allowed Azure regions'
    policyType: 'Custom'
    // Indexed evaluates only resource types that support tags and location.
    mode: 'Indexed'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: {
      effect: denyEffect
      allowedLocations: {
        type: 'Array'
        metadata: { displayName: 'Allowed locations', strongType: 'location' }
      }
    }
    policyRule: {
      if: {
        allOf: [
          { field: 'location', notIn: '[parameters(\'allowedLocations\')]' }
          { field: 'location', notEquals: 'global' }
        ]
      }
      then: { effect: effect }
    }
  }
}

resource requiredTags 'Microsoft.Authorization/policyDefinitions@2025-01-01' = [for item in tagPolicies: {
  name: 'fabric-${item.name}'
  properties: {
    displayName: item.title
    policyType: 'Custom'
    mode: 'Indexed'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: { effect: denyEffect }
    policyRule: {
      if: {
        anyOf: [
          { field: 'tags[\'${item.tag}\']', exists: 'false' }
          { field: 'tags[\'${item.tag}\']', equals: '' }
        ]
      }
      then: { effect: effect }
    }
  }
}]

resource storage 'Microsoft.Authorization/policyDefinitions@2025-01-01' = [for item in storagePolicies: {
  name: 'fabric-${item.name}'
  properties: {
    displayName: item.title
    policyType: 'Custom'
    mode: 'Indexed'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: { effect: denyEffect }
    policyRule: {
      if: { allOf: [storageType, item.violation] }
      then: { effect: effect }
    }
  }
}]

resource privateEndpoint 'Microsoft.Authorization/policyDefinitions@2025-01-01' = {
  name: 'fabric-storage-private-endpoint'
  properties: {
    displayName: 'Storage accounts have an approved private endpoint connection'
    policyType: 'Custom'
    mode: 'Indexed'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: {
      effect: {
        type: 'String'
        metadata: { displayName: 'Effect' }
        allowedValues: ['AuditIfNotExists', 'Disabled']
        defaultValue: 'AuditIfNotExists'
      }
    }
    policyRule: {
      if: storageType
      then: {
        effect: effect
        details: {
          type: 'Microsoft.Storage/storageAccounts/privateEndpointConnections'
          existenceCondition: {
            field: 'Microsoft.Storage/storageAccounts/privateEndpointConnections/privateLinkServiceConnectionState.status'
            equals: 'Approved'
          }
        }
      }
    }
  }
}

// The next two rules have no offline equivalent because workload plans contain neither resource.
resource groupTags 'Microsoft.Authorization/policyDefinitions@2025-01-01' = {
  name: 'fabric-resource-group-tags'
  properties: {
    displayName: 'Resource groups carry ownership and cost tags'
    policyType: 'Custom'
    // Indexed mode skips resource groups, so this rule selects the type in mode All.
    mode: 'All'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: { effect: denyEffect }
    policyRule: {
      if: {
        allOf: [
          { field: 'type', equals: 'Microsoft.Resources/subscriptions/resourceGroups' }
          {
            anyOf: [
              { field: 'tags[\'owner\']', exists: 'false' }
              { field: 'tags[\'environment\']', exists: 'false' }
              { field: 'tags[\'costAllocation\']', exists: 'false' }
            ]
          }
        ]
      }
      then: { effect: effect }
    }
  }
}

resource privateSubnets 'Microsoft.Authorization/policyDefinitions@2025-01-01' = {
  name: 'fabric-private-subnets'
  properties: {
    displayName: 'Subnets disable default outbound access'
    policyType: 'Custom'
    // Subnets have no tags or location of their own.
    mode: 'All'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: { effect: denyEffect }
    policyRule: {
      if: {
        anyOf: [
          {
            allOf: [
              { field: 'type', equals: 'Microsoft.Network/virtualNetworks/subnets' }
              { field: 'Microsoft.Network/virtualNetworks/subnets/defaultOutboundAccess', notEquals: 'false' }
            ]
          }
          {
            allOf: [
              { field: 'type', equals: 'Microsoft.Network/virtualNetworks' }
              {
                count: {
                  field: 'Microsoft.Network/virtualNetworks/subnets[*]'
                  where: {
                    field: 'Microsoft.Network/virtualNetworks/subnets[*].defaultOutboundAccess'
                    notEquals: 'false'
                  }
                }
                greater: 0
              }
            ]
          }
        ]
      }
      then: { effect: effect }
    }
  }
}

output definitionIds array = [for item in concat(tagPolicies, storagePolicies): managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-${item.name}')]
output individualDefinitionIds array = [allowedLocations.id, privateEndpoint.id, groupTags.id, privateSubnets.id]
