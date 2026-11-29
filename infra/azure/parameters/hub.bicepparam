using '../hub.bicep'

param location = 'westeurope'
param tags = { owner: 'platform-network', environment: 'shared', costAllocation: 'platform-network--hub-network' }
param addressPrefix = '10.0.0.0/16'
param workloadPrefix = '10.0.1.0/24'
param endpointPrefix = '10.0.2.0/24'
