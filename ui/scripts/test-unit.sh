#!/usr/bin/env bash
set -euo pipefail

# Run the script checks once, whether the suite is local or sharded in CI.
shard=()
if [[ -n ${UI_TEST_SHARD:-} ]]; then
  shard=("--test-shard=$UI_TEST_SHARD")
fi
if [[ -z ${UI_TEST_SHARD:-} || $UI_TEST_SHARD == 1/* ]]; then
  node --test scripts/check-module-names.test.mjs scripts/check-forms.test.mjs
fi

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/cadence-ui-tests.XXXXXX")
trap 'rm -rf "$tmp_dir"' EXIT
tsrs -p tsconfig.tests.json --outDir "$tmp_dir"
# The same sorted file list must reach every shard, independent of locale.
export LC_ALL=C
NODE_PATH="$PWD/node_modules" node --require "$PWD/tests/stylesheet-stub.cjs" \
  --test --test-concurrency="${UI_TEST_WORKERS:-2}" "${shard[@]}" "$tmp_dir"/tests/*.test.js
