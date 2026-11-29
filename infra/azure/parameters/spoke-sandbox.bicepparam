using '../spoke.bicep'

param environment = 'sandbox'
param location = 'northeurope'
param tags = { owner: 'platform-network', environment: 'sandbox', costAllocation: 'platform-network--sandbox-network' }
param addressPrefix = '10.30.0.0/16'
param workloadPrefix = '10.30.1.0/24'
param endpointPrefix = '10.30.2.0/24'
param hubSubscriptionId = '10000000-0000-4000-8000-000000000002'
