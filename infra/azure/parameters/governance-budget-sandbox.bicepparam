using '../governance/budget.bicep'

param amount = 100
param startDate = '2026-12-01'
param endDate = '2027-12-01'
param contactEmails = ['platform-finops@example.com']
param thresholds = [50, 80, 100]
