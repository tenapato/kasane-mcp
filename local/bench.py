"""Run fresh release CLI processes against an isolated, warm synthetic database."""
import argparse
import json
import math
import os
from pathlib import Path
import platform
import socket
import sqlite3
import statistics
import subprocess
import tempfile
import time
import uuid


def seed(db, workspace, size):
    # Seed through the CLI's schema and its FTS triggers. Setup is untimed.
    rows = (
        (str(uuid.UUID(int=i + 1)), workspace, f"Runbook service{i}",
         f"Release region{i % 50} with a staged migration and verify all workers. " * 4)
        for i in range(size)
    )
    db.executemany(
        """INSERT INTO memories(id,workspace,title,content,source,kind,tags)
           VALUES(?,?,?,?,'fixture','memory','[]')""",
        rows,
    )


def run(binary, count, size, daemon):
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        base = Path(tmp)
        env = dict(os.environ, KASANE_LOCAL_HOME=str(base / "data"))
        repo = base / "repo"
        (repo / ".git").mkdir(parents=True)
        other = base / "other"
        (other / ".git").mkdir(parents=True)

        def call(*args, cwd=repo):
            return json.loads(subprocess.check_output(
                [binary, *args], cwd=cwd, env=env, timeout=5
            ))

        ws = call("init")["workspace_id"]
        practice = call("remember", "--kind", "practice", "--title", "Check",
                        "Verify proxy headers before deploy.")["id"]
        call("init", cwd=other)
        forbidden = call("remember", "--title", "Private", "service0 region0 release",
                         cwd=other)["id"]
        db = sqlite3.connect(base / "data" / "memory.sqlite3")
        with db:
            seed(db, ws, size)
        db.close()
        server = None
        path = str(base / "data" / f"{ws}.sock")

        def read(query):
            if not daemon:
                return call("context", "--task", query)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(3)
                stream.connect(path)
                payload = dict(version=1, task=query, budget=12000)
                stream.sendall(json.dumps(payload).encode() + b"\n")
                with stream.makefile("rb") as response:
                    return json.loads(response.readline())

        try:
            if daemon:
                server = subprocess.Popen([binary, "daemon"], cwd=repo, env=env)
                for _ in range(200):
                    if Path(path).exists() or server.poll() is not None:
                        break
                    time.sleep(.01)
            for query, expected in [("service0", 1), ("region0", min(5, size // 50)),
                                    ("release", 5), ("absentxyz", 0)]:
                samples = []
                for i in range(count + 20):
                    start = time.perf_counter_ns()
                    result = read(query)
                    elapsed = (time.perf_counter_ns() - start) / 1e6
                    ids = result["memory_ids"]
                    matches = result["matched_ids"]
                    top = [str(uuid.UUID(int=1 + j * (50 if query == "region0" else 1)))
                           for j in range(expected)]
                    if (result["workspace_id"] != ws or practice not in ids or forbidden in ids
                            or matches[:5] != top or len(ids) != len(set(ids))
                            or len(result["text"]) != result["characters"]
                            or result["characters"] > 12000):
                        raise RuntimeError(f"incorrect context for {query}")
                    if i >= 20:
                        samples.append(elapsed)
                ordered = sorted(samples)
                print(json.dumps(dict(records=size, query=query, samples=count,
                                      chars=result["characters"],
                                      p50_ms=round(statistics.median(samples), 3),
                                      p95_ms=round(ordered[math.ceil(.95 * count) - 1], 3),
                                      p99_ms=round(ordered[math.ceil(.99 * count) - 1], 3))),
                      flush=True)
            if daemon:
                call("remember", "--title", "Change", "absentxyz")
                if not read("absentxyz")["matched_ids"]:
                    raise RuntimeError("stale daemon cache")
        finally:
            if server:
                server.terminate()
                server.wait(timeout=3)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=200)
    parser.add_argument("--sizes", type=int, nargs="+", default=[100, 10000])
    parser.add_argument("--daemon", action="store_true")
    args = parser.parse_args()
    if args.runs < 1 or any(size < 100 or size % 50 for size in args.sizes):
        parser.error("use positive runs and sizes >=100 divisible by 50")
    print(platform.platform(), "resident IPC exact repeats" if args.daemon else "fresh process", "warm filesystem, JSON decoded")
    for size in args.sizes:
        run(Path(__file__).resolve().parent / "target/release/kasane-local", args.runs, size, args.daemon)
