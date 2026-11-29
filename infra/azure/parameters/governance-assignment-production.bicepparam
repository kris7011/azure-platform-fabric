using '../governance/assignment.bicep'

param definitionGroupId = 'fabric-landing-zones'
param allowedLocations = ['northeurope', 'westeurope']
param effect = 'Deny'
param enforcementMode = 'DoNotEnforce'
