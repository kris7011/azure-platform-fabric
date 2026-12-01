#!/usr/bin/env bash
set -euo pipefail

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release
pwsh -NoProfile -File scripts/check-boundaries.ps1
node --test scripts/tests/recovery.test.mjs
node scripts/validate-observability.mjs

export POSTGRES_PASSWORD="$(openssl rand -hex 24)"
export POSTGRES_PORT=55432
export DATABASE_URL="postgresql://fabric:${POSTGRES_PASSWORD}@127.0.0.1:${POSTGRES_PORT}/fabric?sslmode=disable"
project="fabric-ci-$$"
compose=(docker compose --project-name "$project" -f compose.yaml -f compose.host-db.yaml)
cleanup() {
    "${compose[@]}" down --volumes
}
trap cleanup EXIT
docker compose --profile worker config --quiet
GRAFANA_ADMIN_PASSWORD=unused docker compose -f compose.yaml -f compose.observability.yaml --profile worker config --quiet
docker compose -f compose.yaml -f compose.portal.yaml --profile worker config --quiet
"${compose[@]}" config --quiet
"${compose[@]}" up --build --detach --wait --wait-timeout 90 db
cargo test --locked --workspace --all-features -- --ignored
node scripts/smoke.mjs
node scripts/phase3-demo.mjs
node scripts/phase4-demo.mjs
node scripts/phase5-demo.mjs
