#!/usr/bin/env bash
# Writes the tests a cargo-nextest run passed only on a retry (flaky-tests.sh) to flaky-<name>.txt
# and, when there are any, lists them in the job summary under "Flaky tests (<where>)" with a
# warning, and sets the step's `found` output to true. On a push to main, test-rust.yml keeps the
# file for ci.yml's `flaky` job, which opens an issue for each test.
#
#   .github/scripts/flaky-report.sh target/nextest/ci/junit.xml <name> <where>
set -euo pipefail

usage="usage: flaky-report.sh <junit.xml> <name> <where>"
report="${1:?$usage}"
list="flaky-${2:?$usage}.txt"
where="${3:?$usage}"

"$(dirname "$0")/flaky-tests.sh" "$report" > "$list"
[ -s "$list" ] || exit 0
echo "found=true" >> "$GITHUB_OUTPUT"
echo "::warning::Tests that passed only on a retry ($where): see the job summary."
{
  echo "### Flaky tests ($where)"
  echo
  echo "These failed and then passed on a retry, so the run did not fail. Each is a bug to fix."
  echo
  sed 's/^/- `/; s/$/`/' "$list"
} >> "$GITHUB_STEP_SUMMARY"
