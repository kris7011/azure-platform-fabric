// Groups the custom definitions. Deploy definitions.bicep to the same management group first.
targetScope = 'managementGroup'

@minLength(1)
param allowedLocations array

@allowed(['Audit', 'Deny', 'Disabled'])
param enforcementEffect string

// The bundle drives which rules enforce, so both evaluators share one reviewed source.
var bundle = loadJsonContent('./policy-bundle.json')
var mapped = filter(bundle.rules, rule => rule.azure_reference != null)
var enforced = filter(mapped, rule => rule.effect == 'deny' && rule.id != 'allowed-locations')

var enforcedReferences = [for rule in enforced: {
  policyDefinitionId: managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-${rule.id}')
  policyDefinitionReferenceId: rule.azure_reference
  definitionVersion: '1.*.*'
  groupNames: [startsWith(rule.id, 'storage-') ? 'private-data-access' : 'ownership-and-cost']
  parameters: { effect: { value: '[parameters(\'effect\')]' } }
}]

resource initiative 'Microsoft.Authorization/policySetDefinitions@2025-01-01' = {
  name: 'fabric-baseline'
  properties: {
    displayName: 'Platform Fabric baseline'
    description: 'Regions, ownership and cost tags, and private Storage access.'
    policyType: 'Custom'
    version: '1.0.0'
    metadata: { category: 'Platform Fabric', version: '1.0.0' }
    parameters: {
      effect: {
        type: 'String'
        metadata: { displayName: 'Effect for enforceable rules' }
        allowedValues: ['Audit', 'Deny', 'Disabled']
        defaultValue: enforcementEffect
      }
      allowedLocations: {
        type: 'Array'
        metadata: { displayName: 'Allowed locations', strongType: 'location' }
        defaultValue: allowedLocations
      }
    }
    policyDefinitionGroups: [
      { name: 'location', displayName: 'Location' }
      { name: 'ownership-and-cost', displayName: 'Ownership and cost attribution' }
      { name: 'private-data-access', displayName: 'Private data access' }
    ]
    policyDefinitions: concat(enforcedReferences, [
      {
        policyDefinitionId: managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-allowed-locations')
        policyDefinitionReferenceId: 'allowed-locations'
        definitionVersion: '1.*.*'
        groupNames: ['location']
        parameters: {
          effect: { value: '[parameters(\'effect\')]' }
          allowedLocations: { value: '[parameters(\'allowedLocations\')]' }
        }
      }
      {
        policyDefinitionId: managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-storage-private-endpoint')
        policyDefinitionReferenceId: 'storage-private-endpoint'
        definitionVersion: '1.*.*'
        groupNames: ['private-data-access']
        parameters: {}
      }
      {
        policyDefinitionId: managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-resource-group-tags')
        policyDefinitionReferenceId: 'resource-group-tags'
        definitionVersion: '1.*.*'
        groupNames: ['ownership-and-cost']
        parameters: { effect: { value: '[parameters(\'effect\')]' } }
      }
      {
        policyDefinitionId: managementGroupResourceId('Microsoft.Authorization/policyDefinitions', 'fabric-private-subnets')
        policyDefinitionReferenceId: 'private-subnets'
        definitionVersion: '1.*.*'
        groupNames: ['private-data-access']
        parameters: { effect: { value: '[parameters(\'effect\')]' } }
      }
    ])
  }
}

output initiativeId string = initiative.id
