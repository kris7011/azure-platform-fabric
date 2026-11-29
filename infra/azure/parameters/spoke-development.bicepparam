using '../spoke.bicep'

param environment = 'development'
param location = 'westeurope'
param tags = { owner: 'platform-network', environment: 'development', costAllocation: 'platform-network--development-network' }
param addressPrefix = '10.10.0.0/16'
param workloadPrefix = '10.10.1.0/24'
param endpointPrefix = '10.10.2.0/24'
param hubSubscriptionId = '10000000-0000-4000-8000-000000000002'
