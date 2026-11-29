using '../resource-group.bicep'

param name = 'rg-fabric-sandbox-ledger-sample'
param location = 'northeurope'
param tags = { owner: 'demo-team', workload: 'ledger', environment: 'sandbox', costAllocation: 'demo-team--ledger' }
