targetScope = 'subscription'

@minLength(1)
@maxLength(90)
param name string
@allowed(['westeurope', 'northeurope'])
param location string
param tags object

resource group 'Microsoft.Resources/resourceGroups@2024-03-01' = {
  name: name
  location: location
  tags: tags
}

output resourceGroupId string = group.id
