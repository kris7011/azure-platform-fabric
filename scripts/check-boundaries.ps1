$ErrorActionPreference = 'Stop'

$workspace = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$allowedWorkspace = @{
    'platform-domain' = @()
    'platform-application' = @('platform-domain')
    'platform-infrastructure' = @('platform-domain', 'platform-application')
    'platform-api' = @('platform-domain', 'platform-application', 'platform-infrastructure')
    'platform-worker' = @('platform-application', 'platform-infrastructure')
}
$innerCrates = @('platform-domain', 'platform-application')
$allowedExternal = @{
    'platform-domain' = @('thiserror')
    'platform-application' = @('thiserror', 'uuid', 'serde', 'serde_json', 'sha2', 'hex')
}
# Telemetry SDKs are adapters. Other crates may use them in tests only.
$telemetry = '^(opentelemetry|tracing-opentelemetry|prometheus|metrics)'
$members = @($workspace.packages.name)

foreach ($package in $workspace.packages) {
    $name = $package.name
    if (-not $allowedWorkspace.ContainsKey($name)) {
        throw "Declare the workspace dependency boundary for $name."
    }
    foreach ($dependency in $package.dependencies) {
        $target = $dependency.name
        if ($target -in $members -and $target -notin $allowedWorkspace[$name]) {
            throw "$name may not depend on workspace crate $target."
        }
        if ($target -match $telemetry -and $dependency.kind -ne 'dev' -and $name -ne 'platform-infrastructure') {
            throw "$name may not depend on the telemetry crate $target."
        }
        if ($name -in $innerCrates -and $target -notin $members -and $target -notin $allowedExternal[$name]) {
            throw "Review external dependency $target before adding it to $name."
        }
    }
}

Write-Output 'Workspace dependency boundaries passed.'
