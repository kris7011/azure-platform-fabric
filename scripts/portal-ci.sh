#!/usr/bin/env bash
# Portal, assistance and MCP validation. GitHub Actions and Azure Pipelines run this script.
set -euo pipefail

node scripts/audit-dependencies.mjs

pushd portal
npm ci --ignore-scripts --no-audit --no-fund
npm run lint
npm run typecheck
npm test
npm run build
# The browser comes from the version that the lock file pins.
npx playwright install --with-deps chromium
popd

node scripts/phase7-demo.mjs
node scripts/portal-compose-check.mjs
