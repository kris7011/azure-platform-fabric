// Reviewable assignment for one landing zone management group. Never deployed by this repository.
targetScope = 'managementGroup'

@description('Management group that holds the initiative definition.')
param definitionGroupId string
@minLength(1)
param allowedLocations array
@allowed(['Audit', 'Deny', 'Disabled'])
param effect string
@description('DoNotEnforce records compliance without applying the deny effect.')
@allowed(['Default', 'DoNotEnforce'])
param enforcementMode string

resource assignment 'Microsoft.Authorization/policyAssignments@2025-01-01' = {
  name: 'fabric-baseline'
  properties: {
    displayName: 'Platform Fabric baseline'
    policyDefinitionId: extensionResourceId(
      tenantResourceId('Microsoft.Management/managementGroups', definitionGroupId),
      'Microsoft.Authorization/policySetDefinitions',
      'fabric-baseline'
    )
    definitionVersion: '1.*.*'
    enforcementMode: enforcementMode
    parameters: {
      effect: { value: effect }
      allowedLocations: { value: allowedLocations }
    }
    nonComplianceMessages: [
      { message: 'This resource does not meet the Platform Fabric baseline.' }
      {
        policyDefinitionReferenceId: 'require-cost-allocation-tag'
        message: 'Deploy through a Platform Fabric plan so that the costAllocation tag is set.'
      }
    ]
  }
}

output assignmentId string = assignment.id
