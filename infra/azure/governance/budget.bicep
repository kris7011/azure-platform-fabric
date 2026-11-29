// Reviewable subscription budget. Azure budgets notify people. They do not stop or cap spending.
targetScope = 'subscription'

@minValue(1)
param amount int
@description('First day of a month, yyyy-MM-01.')
@minLength(10)
@maxLength(10)
param startDate string
@minLength(10)
@maxLength(10)
param endDate string
@minLength(1)
@maxLength(5)
param contactEmails array
param thresholds array

resource budget 'Microsoft.Consumption/budgets@2024-08-01' = {
  name: 'fabric-monthly'
  properties: {
    category: 'Cost'
    amount: amount
    timeGrain: 'Monthly'
    timePeriod: { startDate: startDate, endDate: endDate }
    notifications: toObject(thresholds, threshold => 'actual-${threshold}-percent', threshold => {
      enabled: true
      operator: 'GreaterThanOrEqualTo'
      threshold: threshold
      thresholdType: 'Actual'
      contactEmails: contactEmails
    })
  }
}

output budgetId string = budget.id
