"""Synthetic CLI fixture, no network, no ComGu, no measurements for release claims."""
import json
import os
import sys
import time
from pathlib import Path
from uuid import uuid4

argv = sys.argv[1:]
profile = Path(argv[argv.index("--profile") + 1])
state_file = profile / "fixture.json"
ready = profile / "ready"
requested = profile / "stop"

if argv[0] == "setup":
    assert "OPENAI_API_KEY" not in os.environ and "SSH_AUTH_SOCK" not in os.environ
    machine = {"name": argv[argv.index("--name") + 1], "id": str(uuid4()), "confirmed": True}
    state_file.write_text(json.dumps(machine))
    print(json.dumps({"machine": machine, "roots": []}))
elif argv[0] == "start":
    ready.touch()
    while not requested.exists():
        time.sleep(.01)
elif argv[0] == "status":
    if not ready.exists():
        sys.exit(1)
    print(json.dumps({"runtime": "running", "mode": "cli",
                      "machine": json.loads(state_file.read_text()),
                      "connection": {"state": "disconnected", "publicUrl": None, "localUrl": None}}))
elif argv[0] == "stop":
    requested.touch()
else:
    sys.exit(2)
