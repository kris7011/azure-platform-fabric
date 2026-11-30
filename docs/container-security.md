# Container security review

The review covers the Phase 1 local container images and the Rust lockfile. The images are intended for trusted local development with synthetic data. The scan identifies installed packages and bundled binaries associated with advisories. Runtime reachability and exploitability were outside the review.

## Method

The advisory ID count deduplicates reported IDs within each image. The vulnerability-group count merges IDs connected by OSV aliases and treats a Debian CVE identifier and its corresponding CVE as the same ID for grouping. A group uses the highest numeric CVSS score supplied by the scanner. Unscored groups remain visible. Images share packages, so image totals overlap. An advisory bulletin can also cover several CVEs. [OSV output and alias groups](https://google.github.io/osv-scanner/output/) · [CVSS severity bands](https://www.first.org/cvss/v4.0/specification-document)

Fixed versions were reviewed against the package and ecosystem reported in each image. A fix released for an embedded Go dependency requires a rebuilt binary. Debian package upgrades alone leave the bundled binary in place.

## Audit baseline

The retained OSV-Scanner 2.7.1 reports from 28 November 2026 cover the API and PostgreSQL images after the PAM and Zstandard updates and before the HTTP probe change.

| Image | Advisory IDs | Alias groups | Critical | High | Medium | Low | Unscored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| API | 185 | 185 | 13 | 57 | 87 | 16 | 12 |
| PostgreSQL | 251 | 251 | 7 | 52 | 97 | 21 | 74 |

The counts happen to match between IDs and groups in each baseline image. The PostgreSQL report lists fixed upstream versions for 61 Go dependency groups. Those fixes require a replacement for the bundled `gosu` binary. The other 190 PostgreSQL groups and all 185 API groups lacked a fixed version for their reported package and ecosystem in those reports. Examples include glibc, zlib, and Cyrus SASL. Debian urgency flags and upstream CVSS ratings can differ. The table uses scanner-provided CVSS.

## Release image scan

OSV-Scanner 2.7.1 scanned the Linux images from the passing Compose smoke run on 28 November 2026 with `--all-vulns`. The Cargo.lock scan reported no findings across 208 packages.

| Image | Advisory IDs | Alias groups | Critical | High | Medium | Low | Unscored | Upstream fix listed | No fix listed for the reported package and ecosystem |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| API | 158 | 158 | 4 | 42 | 83 | 22 | 7 | 0 | 158 |
| Worker | 109 | 109 | 3 | 25 | 60 | 15 | 6 | 0 | 109 |
| PostgreSQL | 252 | 252 | 7 | 53 | 97 | 21 | 74 | 61 | 191 |

The scans contain no remaining Debian 12 fixed-version match. The 61 upstream fixes are for Go dependencies embedded in PostgreSQL's bundled privilege-drop helper. Image counts overlap and reflect a point-in-time advisory database. The API's BusyBox finding CVE-2026-136411 concerns the `tftpd` applet. The Compose probe invokes the `wget` applet against a fixed loopback URL with proxying disabled, and the stack defines no TFTP service. The advisory remains in the reported counts. [Debian BusyBox advisory](https://security-tracker.debian.org/tracker/CVE-2026-136411)

## Phase 6 images

The optional overlay pins five images by version and digest: the OpenTelemetry Collector, Prometheus, Tempo, Grafana and a static BusyBox that is copied into the Collector and Tempo images for their health probe. All four services run as their images' non-root users with a read-only root filesystem, no capabilities, `no-new-privileges`, a memory limit and a process limit. Grafana has anonymous access, sign-up, update checks, usage reporting, plugin installation and external snapshots disabled.
OSV-Scanner 2.7.1 scanned the four pulled images on 29 November 2026 with `--all-vulns`, and the Cargo.lock scan reported no findings across 257 packages. The static BusyBox image has no package database, so the scanner found nothing to check, which is not a clean result.

| Image | Alias groups | Critical | High | Medium | Low | Unscored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| OpenTelemetry Collector 0.166.0 | 2 | 0 | 0 | 0 | 0 | 2 |
| Prometheus 3.13.5 | 13 | 0 | 2 | 3 | 0 | 8 |
| Tempo 2.10.10 | 17 | 0 | 2 | 4 | 0 | 11 |
| Grafana 12.4.16 | 61 | 3 | 16 | 22 | 3 | 17 |

Two of the three critical Grafana groups, GHSA-rgjg-66cx-5x9m and GHSA-mpv3-g8m3-3fjc, are reported against the module version `(devel)`, which the scanner cannot compare with the fixed release. The third is in Alpine's `zlib`. Reachability was not analyzed and no finding was dismissed. Grafana is the component with the most exposure and is therefore the only published one, on loopback, behind a generated password. Raise the pins and repeat the scan before any use beyond this host.

## Remediation decisions

- Apply Debian updates during image builds. The previous audit verified that PAM and Zstandard updates removed five reported advisory IDs from each affected image. [Debian PAM advisory](https://security-tracker.debian.org/tracker/DLA-4941-1) · [Debian Zstandard tracker](https://security-tracker.debian.org/tracker/source-package/libzstd)
- Keep the API probe on container loopback. Use the BusyBox HTTP client for the probe and keep extra HTTP clients out of the worker image. This removes an unnecessary dependency on the broader curl stack.
- Keep the official PostgreSQL 17 Bookworm entrypoint and data layout. The image bundles `gosu` 1.19, whose published binary uses Go 1.24.6 and `golang.org/x/sys` 0.1.0. A custom rebuild would require ownership of the privilege-drop binary, its toolchain, and its compatibility tests. Review a newer upstream build when available. [gosu releases](https://github.com/tianon/gosu/releases)
- Consider a different base distribution or a reduced runtime image if the deployment scope changes. Such a change needs fresh package scans, probe verification, and PostgreSQL entrypoint and data compatibility testing.

## Repeat the review

Build with fresh base images and package layers, then scan the resulting image tags. Run the smoke suite after changing an image. Retain raw scanner output locally when it includes image build or machine metadata.

```bash
docker build --pull --no-cache --target api -t fabric-security-api:local .
docker build --pull --no-cache --target worker -t fabric-security-worker:local .
docker build --pull --no-cache --target database -t fabric-security-db:local .
osv-scanner scan source --lockfile=Cargo.lock
osv-scanner scan image --all-vulns fabric-security-api:local
osv-scanner scan image --all-vulns fabric-security-worker:local
osv-scanner scan image --all-vulns fabric-security-db:local
node scripts/smoke.mjs
```
