"""Record or compare two live backends. See contract.md for disposable DB setup."""

from datetime import datetime
from hashlib import sha256
import json
import os
from pathlib import Path
import re

import selfhost_e2e as web
import workflow_e2e as flow
from common import db

# Values generated separately by each database differ. Give each ID a stable
# ordinal so that equal IDs must still be equal throughout the whole workflow.
ids = {}
dynamic_id = re.compile(r"\bc[a-z0-9]{24}\b")
dates = {"createdOn", "executedOn", "lastActiveOn", "expiresOn", "lastUsedOn"}
encoded = {
    "properties", "variables", "request", "responseMetadata", "exportedCollection",
    "exportCollectionsToJSON", "data",
}


def identify(value):
    return ids.setdefault(value, f"@{len(ids) + 1}")


def normalize(value, key=""):
    if isinstance(value, dict):
        return {k: normalize(value[k], k) for k in sorted(value)}
    if isinstance(value, list):
        items = [normalize(item) for item in value]
        # The original fetchUserEnvironments has no orderBy. Leave ordered
        # collections, request lists, user histories and search pages intact.
        if key == "environments":
            items.sort(key=lambda item: (item["name"], item["id"]))
        return items
    if not isinstance(value, str):
        return value
    if key == "token":
        assert value
        return "[issued]"
    if key in dates:
        assert datetime.fromisoformat(value.replace("Z", "+00:00")).tzinfo
        return "[timestamp]"
    if key in encoded:
        return {"json": normalize(json.loads(value))}
    if key in ("id", "uid", "userUid", "creatorUid") or key.endswith("ID"):
        return identify(value)
    return dynamic_id.sub(lambda match: identify(match.group()), value)


def digest(value):
    return sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def execute():
    assert db('SELECT count(*) FROM "User"') == "0", "Requires an empty disposable database"
    trace = []
    real_run = flow.run

    def record(token, document, *, denied=False, **variables):
        result = real_run(token, document, denied=denied, **variables)
        path = flow.document_path(document)
        outcome = [error["message"] for error in result] if denied else result
        trace.append({
            "document": path.relative_to(flow.PACKAGES).as_posix(),
            "query_sha256": sha256(path.read_bytes()).hexdigest(),
            "denied": denied,
            "outcome_sha256": digest(normalize(outcome)),
        })
        return result

    # Observe the actual HTTP helper. Every request and assertion still runs.
    flow.run = web.run = record
    try:
        flow.team_flow()
        flow.personal_flow()
        flow.selfhost_flow()
        flow.admin_flow()
        print(f"Core workflows: {len(trace)} calls, {len(flow.used)} documents")
        web.additional_flows()
    finally:
        flow.run = web.run = real_run
    print(f"Combined: {len(trace)} calls, {len(flow.used)} documents, "
          f"{sum(row['denied'] for row in trace)} expected rejections")
    return trace


if __name__ == "__main__":
    target = os.getenv("WORKFLOW_TRACE")
    checked_in = Path(__file__).with_name("original-workflows.json")
    baseline = Path(os.getenv("WORKFLOW_BASELINE", checked_in))
    if os.getenv("WORKFLOW_RECORD_ORIGINAL") == "1":
        if not target:
            raise SystemExit("Set WORKFLOW_TRACE to a new file")
        baseline = None
    if target and baseline and Path(target).resolve() == baseline.resolve():
        raise SystemExit("Use separate output and baseline paths")
    actual = execute()
    if target:
        Path(target).write_text(json.dumps(actual, indent=2) + "\n", encoding="utf-8")
    if baseline:
        expected = json.loads(baseline.read_text(encoding="utf-8"))
        assert len(expected) == len(actual), (len(expected), len(actual))
        differences = [
            (index, item["document"]) for index, item in enumerate(actual, 1)
            if item != expected[index - 1]
        ]
        if differences:
            raise SystemExit(f"Differing calls: {differences}")
        print("All recorded outcomes match")
