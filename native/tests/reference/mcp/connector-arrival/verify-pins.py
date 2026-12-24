import hashlib
from pathlib import Path
import subprocess
import sys

repo = Path(sys.argv[1]).resolve()
tree = Path(sys.argv[2]).resolve()
legacy = "11bcbf23d30b2332483e78bbcd29b3be6cebdbb6"
native = "4da0a9ceb902cfa06853fbf2542a34a223957671"
sources = {
    "src/main/mcp/server.ts": "a2829313efdb7b4b208684acd78cdc57d057d12e9ea5210cdb678b37d5d29be6",
    "src/main/mcp/credential.ts": "ba597e668c37599c031adfa25589104db3a9066cacddd340333288c1104b34e1",
    "src/main/connection.ts": "b443969d0f631839caf304d723227f4b00913ead997288fed5947b01b6380a3d",
    "test/mcp.test.ts": "4ac06b83ba92a83c11aef0ad9d6a1d09fb887564dd9f213b5e18eb54b68c08f2",
    "test/gemini-core-boundary.test.ts": "bb56ed91737ad252f3f549a8df7cf6da3b1a45a0a6b159033f8ccce4eb7fab6b",
}

def at(ref, f):
    return subprocess.check_output(["git", "-C", str(repo), "show", ref + ":" + f])

for f, expected in sources.items():
    if hashlib.sha256(at(legacy, f)).hexdigest() != expected:
        raise SystemExit("legacy source mismatch: " + f)

# Read already available source only, whether in the staged fixture tree
# or in an exact clean checkout. Do not install or unlock anything.
for crate in ("comgu-profile", "comgu-local-control", "comgu-mcp-admission"):
    files = ["Cargo.toml", "src/lib.rs"]
    if crate == "comgu-mcp-admission":
        files.append("THIRD_PARTY_NOTICES.txt")
    for file in files:
        rel = "native/crates/" + crate + "/" + file
        if at(native, rel) != (tree / rel).read_bytes():
            raise SystemExit("native checkout source mismatch: " + rel)

print("5 exact v4 source file fingerprints and 7 exact v5 source files verified")
