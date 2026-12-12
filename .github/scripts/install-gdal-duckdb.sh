#!/usr/bin/env bash
# Installs GDAL's command line programs and DuckDB's for the tests that run them
# (gdal-duckdb-tests.sh), and puts DuckDB on the PATH of the job's later steps. GDAL comes from the
# runner's packages (RustGIS needs 3.8 or later; the versions are printed); DuckDB's program is
# pinned by checksum.
set -euo pipefail

DUCKDB_VERSION=2.0.1
DUCKDB_SHA256=b676268be4d39e4e41a904442c9796c9914e645cc085c7505f048f2c992b5eca

# A source the runner's image adds but GDAL doesn't come from (one answered 403) fails the update
# on its own; installing from Ubuntu's archive then says whether that matters.
sudo apt-get update -qq || echo "::warning::apt-get update failed for a package source; installing GDAL anyway"
sudo apt-get install -y --no-install-recommends gdal-bin
curl -fsSL --retry 5 --retry-all-errors -o "$RUNNER_TEMP/duckdb.tar.gz" \
  "https://github.com/duckdb/duckdb/releases/download/v$DUCKDB_VERSION/duckdb-cli-linux-amd64.tar.gz"
echo "$DUCKDB_SHA256  $RUNNER_TEMP/duckdb.tar.gz" | sha256sum -c -
mkdir -p "$RUNNER_TEMP/duckdb"
tar -xzf "$RUNNER_TEMP/duckdb.tar.gz" -C "$RUNNER_TEMP/duckdb" duckdb
echo "$RUNNER_TEMP/duckdb" >> "$GITHUB_PATH"
# DuckDB Spatial, which every query loads, installed now so a download that fails says so here.
"$RUNNER_TEMP/duckdb/duckdb" -c "INSTALL spatial; LOAD spatial;"
# A stale package index (the update above failing) could give an older GDAL: refuse one below 3.8.
gdal_line=$(ogrinfo --version)
echo "$gdal_line"
gdal_version=$(sed -nE 's/^GDAL ([0-9]+\.[0-9]+(\.[0-9]+)?).*/\1/p' <<<"$gdal_line")
if [ -z "$gdal_version" ] || [ "$(printf '%s\n' 3.8 "$gdal_version" | sort -V | head -n1)" != 3.8 ]; then
  echo "::error::Not GDAL 3.8 or later, which RustGIS needs: $gdal_line"
  exit 1
fi
"$RUNNER_TEMP/duckdb/duckdb" --version
