"""Exercise resident context while two processes contend over each revision."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

binary = Path(__file__).resolve().parent / "target/release/kasane-local"
with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
    root = Path(tmp)
    repo = root / "repo"
    (repo / ".git").mkdir(parents=True)
    env = dict(os.environ, KASANE_LOCAL_HOME=str(root / "data"))

    def invoke(*args):
        return subprocess.run([binary, *args], env=env, cwd=repo, capture_output=True, timeout=10)

    def success(*args):
        proc = invoke(*args)
        proc.check_returncode()
        return json.loads(proc.stdout)

    workspace = success("init")["workspace_id"]
    note = success("remember", "--title", "Runbook", "initial")
    socket_path = root / "data" / (workspace + ".sock")

    def read():
        with socket.socket(socket.AF_UNIX) as stream:
            stream.settimeout(5)
            stream.connect(str(socket_path))
            stream.sendall(b'{"task":"Runbook","version":1,"budget":12000}\n')
            with stream.makefile("rb") as output:
                return json.loads(output.readline())

    daemon = subprocess.Popen([binary, "daemon"], env=env, cwd=repo)
    try:
        for _ in range(300):
            if socket_path.exists():
                break
            time.sleep(.01)
        assert "initial" in read()["text"]
        with ThreadPoolExecutor(max_workers=2) as pool:
            for revision in range(1, 101):
                jobs = [pool.submit(invoke, "remember", "--id", note["id"],
                                    "--expected-revision", str(revision), "--title",
                                    "Runbook", f"change-{revision}-{label}")
                        for label in ("a", "b")]
                live = read()
                assert live["memory_ids"] == [note["id"]]
                results = [job.result() for job in jobs]
                wins = [json.loads(result.stdout) for result in results if result.returncode == 0]
                assert len(wins) == 1 and wins[0]["revision"] == revision + 1
                assert all(b"conflict" in p.stderr for p in results if p.returncode)
                assert wins[0]["content"] in read()["text"]
        success("forget", note["id"], "--expected-revision", "101")
        assert read()["memory_ids"] == []
        print("100 acknowledged updates, 100 rejected stale writers, no stale reads after commit or forget.")
    finally:
        daemon.terminate()
        daemon.wait(timeout=5)
