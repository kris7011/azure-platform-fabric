# Collector outage

`FabricTelemetryCollectorUnavailable` means that the state of the service is unknown. It is not evidence of an outage, and the absence of other alerts is not evidence of health. `FabricApiUnavailable` and `FabricWorkerUnavailable` stay silent during a collector outage because they require a healthy collector.

1. Check the service directly with `/health/ready` and the execution endpoint of a recent workload. Commands, jobs and governance decisions do not depend on telemetry.
2. Check the collector with `docker compose -f compose.yaml -f compose.observability.yaml ps otel-collector` and its logs. Warnings about the memory limiter mean that it refuses data to protect itself.
3. Validate a changed configuration with `node scripts/validate-observability.mjs` before starting it again.
4. Start it with `docker compose -f compose.yaml -f compose.observability.yaml up --no-build --wait otel-collector`. Each application logs `telemetry export failed` once when exports begin to fail and `telemetry export recovered` when they succeed again.
5. Counters are cumulative in the application, so their totals are correct after the gap, unless a process restarted during it. `rate` and `increase` over the gap are estimates. Gauges and traces from the gap are lost. Spans above the queue limit were dropped by design.
6. Note the gap in the incident record. Error budgets and coverage calculated across it are incomplete.

For `FabricTraceBackendUnavailable`, check the Tempo container and the free space of its volume. Metrics and alerts do not depend on Tempo. The collector holds at most 256 batches and retries for 30 seconds.

If the collector cannot be repaired, run the applications with `TELEMETRY_MODE=disabled`. They need a restart for that, so prefer waiting when the service itself is healthy.
