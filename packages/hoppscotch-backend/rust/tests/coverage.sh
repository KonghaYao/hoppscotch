#!/usr/bin/env bash
# Add document coverage to the full suite on the same disposable database.
set -euo pipefail
cd "$(dirname "$0")"
DOCUMENT_LOG=$(mktemp)
OPERATION_LOG=$(mktemp)
export DOCUMENT_LOG OPERATION_LOG
trap 'rm -f "$DOCUMENT_LOG" "$OPERATION_LOG"' EXIT
bash run.sh
python3 document_coverage.py --summary
node verify-operation-coverage.mjs
if [[ -n "${DOCUMENT_REPORT:-}" ]]; then
    sort "$DOCUMENT_LOG" | uniq -c > "$DOCUMENT_REPORT"
fi
