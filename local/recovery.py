"""Destructive failure simulation confined to temporary homes and a synthetic repository."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--previous", type=Path, help="optional schema-4 release binary")
parser.add_argument("--binary", type=Path, default=Path(__file__).parent / "target/release/kasane-local")
args = parser.parse_args()
current = args.binary.resolve()
old = args.previous.resolve() if args.previous else current

with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
    base = Path(tmp)
    repo = base / "repo"
    (repo / ".git").mkdir(parents=True)
    home = base / "data"
    backup = base / "backup"

    def run(binary, *params, storage=home, expect_error=False):
        output = subprocess.run([binary, *params], cwd=repo, capture_output=True,
                                env={"KASANE_LOCAL_HOME": str(storage)}, timeout=15)
        if expect_error:
            assert output.returncode and b"unsupported local schema" in output.stderr
            return
        output.check_returncode()
        return json.loads(output.stdout)

    run(old, "init")
    note = run(old, "remember", "--title", "Durable", "preserved")
    shutil.copytree(home, backup)
    assert run(current, "get", note["id"]) == note
    if args.previous:
        run(old, "status", expect_error=True)
        assert run(old, "get", note["id"], storage=backup) == note

    # Spill uncommitted pages to disk and leave the rollback journal behind.
    worker = """
import os, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.execute("PRAGMA cache_size=5")
db.execute("BEGIN IMMEDIATE")
db.execute("UPDATE memories SET title='uncommitted',revision=revision+1")
db.execute("CREATE TABLE spill(data BLOB)")
for _ in range(50):
    db.execute("INSERT INTO spill VALUES(zeroblob(65536))")
os._exit(27)
"""
    db = home / "memory.sqlite3"
    result = subprocess.run([sys.executable, "-c", worker, str(db)], timeout=15)
    assert result.returncode == 27 and Path(str(db) + "-journal").exists()
    assert run(current, "get", note["id"]) == note
    assert run(current, "start", "--task", "uncommitted")["matched_ids"] == []
    assert run(current, "start", "--task", "preserved")["matched_ids"] == [note["id"]]
    run(current, "repair")
    assert run(current, "export") == note
    print("Rollback journal, original revision, FTS and export verified.")
    if args.previous:
        print("Verified stopped-home upgrade, downgrade rejection and rollback to separate snapshot.")
