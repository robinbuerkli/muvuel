#!/bin/sh
set -eu

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
  echo 'Usage: npm run bench:navigation -- /path/to/benchmark-fixture.json' >&2
  exit 2
fi

export JSON_WORKBENCH_BENCH_FILE="$(realpath "$1")"
export JSON_WORKBENCH_TEST_DATA_DIR="$(mktemp -d)"

npm run desktop -- dev --config '{
  "identifier": "org.jsonworkbench.benchmark",
  "build": {
    "beforeDevCommand": "npm exec -- vite ui --host localhost --port 1421 --strictPort",
    "devUrl": "http://localhost:1421"
  }
}'
