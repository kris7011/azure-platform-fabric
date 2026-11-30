# The Collector and Tempo images contain no shell. A static BusyBox lets Compose probe their health.
FROM busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478 AS probe

FROM otel/opentelemetry-collector:0.166.0@sha256:5dfb40297a8da893e4e9b6b98d3ddbdd9082f73611170d6381e355e08b235334 AS collector
COPY --from=probe /bin/busybox /usr/local/bin/busybox

FROM grafana/tempo:2.10.10@sha256:12b0820f13ffa10ce956b6e9acc3b03f3cffded99109be6cc09d106fe56e5d38 AS tempo
COPY --from=probe /bin/busybox /usr/local/bin/busybox
