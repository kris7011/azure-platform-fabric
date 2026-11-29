using '../spoke.bicep'

param environment = 'production'
param location = 'westeurope'
param tags = { owner: 'platform-network', environment: 'production', costAllocation: 'platform-network--production-network' }
param addressPrefix = '10.20.0.0/16'
param workloadPrefix = '10.20.1.0/24'
param endpointPrefix = '10.20.2.0/24'
param hubSubscriptionId = '10000000-0000-4000-8000-000000000002'
