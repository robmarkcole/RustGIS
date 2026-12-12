#!/usr/bin/env bash
# Runs the tests that use GDAL or DuckDB again, now that install-gdal-duckdb.sh has installed both,
# with cargo-nextest's `ci` profile and the arguments given (the packages, or an archive and a
# slice). The job sets RUSTGIS_REQUIRE_GDAL and RUSTGIS_REQUIRE_DUCKDB, so a missing program fails
# a test rather than skipping it. Pull requests and the merge queue (EVENT) run the tests that call
# `test_runs()` (gdal-duckdb-filter.py); pushes to main and manual runs run the whole rustgis-data
# and rustgis-engine suites, so a test that reaches GDAL or DuckDB some other way is caught too.
#
#   .github/scripts/gdal-duckdb-tests.sh <cargo nextest run arguments>
set -euo pipefail

# The first run's report is kept for slow-tests.sh; this run writes its own.
if [ -f target/nextest/ci/junit.xml ]; then
  mv target/nextest/ci/junit.xml target/nextest/ci/junit-first.xml
fi
if [ "${EVENT:-}" = pull_request ] || [ "${EVENT:-}" = merge_group ]; then
  filter="$(python3 "$(dirname "$0")/gdal-duckdb-filter.py")"
else
  filter='package(rustgis-data) | package(rustgis-engine)'
fi
cargo nextest run --profile ci --no-tests=warn -E "$filter" "$@"
