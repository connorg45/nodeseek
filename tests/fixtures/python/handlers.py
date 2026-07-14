"""Fixture exercising bare excepts, prints, and nested calls."""

import json
import logging

log = logging.getLogger(__name__)


def load(path):
    try:
        with open(path) as handle:
            return json.loads(handle.read())
    except:  # bare except: swallows KeyboardInterrupt too
        print("failed to load", path)
        return None


def save(path, payload):
    try:
        with open(path, "w") as handle:
            handle.write(json.dumps(payload))
    except OSError as err:
        log.error("write failed: %s", err)
        raise


def report(rows):
    print("total", len(rows))
    for row in rows:
        print(row)
    return len(rows)


def summarize(rows):
    try:
        return sum(row["value"] for row in rows)
    except:
        print("bad rows")
        return 0
