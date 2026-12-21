"""Hash-only public hook/source provenance; no Cargo, network or extraction."""
from collections import defaultdict
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import stat
import sys
import tarfile
import tomllib
from urllib.parse import urlsplit
import zlib

MAX_PARSER_READ = 128 * 1024
STREAM_CHUNK = 32 * 1024

class InputError(ValueError):
    pass

class BoundedGzipTar:
    """Sequential, positive-output-limit gzip adapter beneath TarFile's parser.

    Count actual produced bytes, not just declared member sizes. Tar's PAX and
    GNU metadata are handled by the standard parser only after a bounded read.
    """

    def __init__(self, raw, expanded_limit, parser_read_limit=MAX_PARSER_READ):
        self.raw = raw
        self.expanded_limit = expanded_limit
        self.parser_read_limit = parser_read_limit
        self.decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
        self.pending = b""
        self.pos = 0
        self.eof = False

    def tell(self):
        return self.pos

    def _chunk(self, maximum):
        if self.eof:
            return b""
        maximum = min(maximum, STREAM_CHUNK, self.expanded_limit - self.pos)
        # max_length=0 means *unbounded* to zlib, so never pass zero.
        if maximum <= 0:
            raise InputError("gzip expanded byte ceiling reached before confirmed end")
        while True:
            source = self.pending or self.raw.read(STREAM_CHUNK)
            chunk = self.decoder.decompress(source, maximum)
            self.pending = self.decoder.unconsumed_tail
            self.pos += len(chunk)
            if self.decoder.eof:
                # Cargo crate archives are expected to have one gzip stream.
                if self.decoder.unused_data or self.pending or self.raw.read(1):
                    raise InputError("trailing or concatenated gzip data is unsupported")
                self.eof = True
            if chunk or self.eof:
                return chunk
            if not source:
                raise InputError("truncated gzip stream")

    def read(self, size):
        if not 0 <= size <= self.parser_read_limit:
            raise InputError("tar parser read exceeds bounded metadata request")
        if size > self.expanded_limit - self.pos and not self.eof:
            raise InputError("tar parser request exceeds remaining expansion budget")
        result = bytearray()
        while len(result) < size:
            block = self._chunk(size - len(result))
            if not block:
                break
            result.extend(block)
        return bytes(result)

    def seek(self, offset, whence=0):
        if whence != 0 or not self.pos <= offset <= self.expanded_limit:
            raise InputError("tar seek is not forward within expansion budget")
        while self.pos < offset:
            if not self._chunk(offset - self.pos):
                raise InputError("tar seek reached truncated archive")
        return self.pos

    def finish(self):
        # Tar parsing stops at the first end block; also count/drain all remaining
        # expanded data and verify the gzip trailer before accepting the scan.
        while self._chunk(STREAM_CHUNK):
            pass


GRAPH_SHA = "273b9b72b76ba5289465ded7b09232c9373899947a17468665aeaf9d5ee8d881"
LOCK_SHA = "52334d4d3b36b8c636a76a08672b4d7d70e8d0aa6df85116ef10466443cdbd8b"
ROOT = "comgu-native-home@0.1.0"
LOCAL_BUILD = "6aeeab41bc35efde4e3c2b644a6248f7fc06d24ae30b75c0d33491cbb0c1fa31"
EXTRA = {
    "tauri@2.13.1", "tauri-build@2.8.1", "tauri-codegen@2.8.1", "tauri-macros@2.8.1",
    "tauri-utils@2.11.1", "tauri-runtime@2.13.1", "tauri-runtime-wry@2.14.0",
    "tauri-winres@0.3.7", "wry@0.58.2", "embed-resource@3.0.12", "find-msvc-tools@0.1.18",
    "cc@1.15.0", "vswhom@0.1.0", "vswhom-sys@0.1.3", "webview2-com-sys@0.39.1",
    "webview2-com-macros@0.8.1",
}
NAME = r"[A-Za-z0-9][A-Za-z0-9_+.-]{0,159}"
HEX64 = r"[0-9a-f]{64}"
VCS = ".cargo_vcs_info.json"
SOURCE_SUFFIXES = (".rs", ".c", ".cc", ".cpp", ".cxx", ".h", ".hpp", ".rc", ".xml", ".lib", ".dll", ".a", ".winmd")
ARCHIVE_MAX = 12 * 1024 * 1024
COMPRESSED_TOTAL = 96 * 1024 * 1024
EXPANDED_MAX = 64 * 1024 * 1024
EXPANDED_TOTAL = 384 * 1024 * 1024
REPORT_MAX = 1024 * 1024
# Published webview2-com-sys 0.39.1 names, upstream crate VCS commit
# edc2caf886175ccaebe86078c9cfe1ae2a187328. Require exact member size for
# these known static loaders, still under the full published archive SHA.
WEBVIEW2_PACKAGE = "webview2-com-sys@0.39.1"
WEBVIEW2_STATIC_LOADER_BYTES = {
    "arm64/WebView2LoaderStatic.lib": 10_505_262,
    "x64/WebView2LoaderStatic.lib": 10_500_472,
    "x86/WebView2LoaderStatic.lib": 10_465_074,
}

class EvidenceRefused(InputError):
    def __init__(self, category):
        super().__init__("unsupported exact evidence shape")
        self.category = category

def check(ok, category=31):
    if not ok:
        raise EvidenceRefused(category)

def regular(path, maximum):
    st = path.lstat()
    check(stat.S_ISREG(st.st_mode) and not getattr(st, "st_file_attributes", 0) & 0x400)
    check(0 < st.st_size <= maximum)
    with path.open("rb") as f:
        data = f.read(maximum+1)
    check(len(data) == st.st_size)
    return data

def public_path(value):
    return (isinstance(value, str) and len(value) <= 360
            and bool(value) and all(re.fullmatch(r"[A-Za-z0-9_.+-]{1,160}", p)
                                    and p not in (".","..") for p in value.split("/")))

def public_repo(value):
    if not isinstance(value, str) or len(value) > 240:
        return None
    u = urlsplit(value)
    if (u.scheme != "https" or u.netloc != "github.com" or u.query or u.fragment
            or not re.fullmatch(r"/[A-Za-z0-9][A-Za-z0-9_.-]{0,99}/[A-Za-z0-9][A-Za-z0-9_.-]{0,99}/?", u.path)):
        return None
    return "https://github.com" + u.path.rstrip("/").removesuffix(".git")

def build_evidence(raw, key, expected_hash, targets, all_source, expanded_budget):
    check(0 < len(raw) <= ARCHIVE_MAX and sha256(raw).hexdigest() == expected_hash, 1)
    check(0 < expanded_budget, 2)
    limits = min(EXPANDED_MAX, expanded_budget)
    stream = BoundedGzipTar(BytesIO(raw), limits)
    prefix = key.replace("@", "-", 1) + "/"
    found = {}
    payloads = {}
    with tarfile.open(fileobj=stream, mode="r:") as archive:
        for ordinal, member in enumerate(archive, 1):
            check(ordinal <= 12_000 and 0 <= member.size <= EXPANDED_MAX, 3)
            if not member.name.startswith(prefix):
                continue
            rel = member.name[len(prefix):]
            keep = rel in targets or rel in {"Cargo.toml", VCS}
            if all_source and rel.lower().endswith(SOURCE_SUFFIXES):
                keep = True
            if not keep:
                continue
            check(public_path(rel) and member.isfile() and rel not in found and len(found)<1400, 3)
            expected_native_size = (WEBVIEW2_STATIC_LOADER_BYTES.get(rel)
                                    if key == WEBVIEW2_PACKAGE else None)
            if expected_native_size is not None:
                check(member.size == expected_native_size, 2)
            else:
                check(member.size <= 6*1024*1024, 2)
            capture = rel in {"Cargo.toml", VCS}
            if capture:
                check(0 < member.size <= 256*1024, 2)
            h = sha256()
            mem = bytearray()
            count = 0
            with archive.extractfile(member) as source:
                for chunk in iter(lambda: source.read(STREAM_CHUNK), b""):
                    h.update(chunk)
                    count += len(chunk)
                    check(count <= member.size, 5)
                    if capture: mem.extend(chunk)
            check(count == member.size, 5)
            found[rel] = {"bytes":count, "sha256":h.hexdigest()}
            if capture: payloads[rel] = bytes(mem)
    stream.finish()
    check(set(targets) <= set(found) and "Cargo.toml" in found, 4)
    pkg = tomllib.loads(payloads["Cargo.toml"].decode("utf-8"))["package"]
    check(pkg["name"]+"@"+pkg["version"]==key, 4)
    vcs = None
    if VCS in payloads:
        try:
            data = json.loads(payloads[VCS])
            git = data.get("git", {})
            candidate = git.get("sha1", "")
            position = data.get("path_in_vcs", "")
            repo = public_repo(pkg.get("repository"))
            if (re.fullmatch(r"[a-f0-9]{40}", candidate) and git.get("dirty", False) is False
                    and (not position or public_path(position)) and repo):
                vcs = {"github":repo,"commit":candidate,"crate_relative_root":position}
        except (TypeError, ValueError, KeyError, AttributeError):
            pass
    return {"package":key, "archive_checksum":expected_hash, "required_targets":list(sorted(targets)),
            "registry_members":found, "public_vcs_locator":vcs},stream.tell()

def cache_root(home):
    cache = home/"registry"/"cache"
    choices = list(cache.iterdir())
    check(len(choices)==1, 34)
    d=choices[0]; st=d.lstat()
    check(stat.S_ISDIR(st.st_mode) and not getattr(st,"st_file_attributes",0) & 0x400
          and re.fullmatch(r"index\.crates\.io-[a-f0-9]{16}",d.name), 34)
    return d

def main(args):
    check(len(args)==5)
    evidence, lock, home, source, out = map(Path,args)
    graph_raw = regular(evidence, 2*1024*1024)
    lock_raw = regular(lock, 256*1024)
    check(sha256(graph_raw).hexdigest()==GRAPH_SHA and sha256(lock_raw).hexdigest()==LOCK_SHA, 32)
    graph=json.loads(graph_raw)
    packages={p["package"]:p["lock_checksum"] for p in graph["packages"]}
    check(len(packages)==218 and len(graph["conservative_hook_envelope"])==51 and EXTRA<=set(packages), 33)
    locked={p["name"]+"@"+p["version"]:p.get("checksum") for p in tomllib.loads(lock_raw.decode())["package"]
            if p.get("source") in (None,"registry+https://github.com/rust-lang/crates.io-index")}
    check(len(locked)==368 and set(packages)<=set(locked) and all(locked[k]==v for k,v in packages.items()), 32)
    scopes=defaultdict(set)
    for hook in graph["conservative_hook_envelope"]:
        check(hook["package"] in packages and public_path(hook["src"]), 33)
        scopes[hook["package"]].add(hook["src"])
    check(scopes.pop(ROOT)=={"build.rs"} and sha256(regular(source/"build.rs",4096)).hexdigest()==LOCAL_BUILD, 33)
    for key in EXTRA:
        scopes[key]  # optional supporting compile code, not proof it is used
    check(len(scopes)<=66, 33)
    try:
        directory=cache_root(home)
    except OSError:
        raise EvidenceRefused(34) from None
    consumed=expanded=0
    result=[]
    for ordinal,key in enumerate(sorted(scopes),1):
        name,version = key.split("@",1)
        check(re.fullmatch(NAME,name) and re.fullmatch(NAME,version)
              and re.fullmatch(HEX64,packages[key]), 33)
        try:
            raw=regular(directory/(name+"-"+version+".crate"),ARCHIVE_MAX)
        except (InputError,OSError):
            raise EvidenceRefused(4096 + ordinal*16 + 1) from None
        consumed+=len(raw)
        check(consumed<=COMPRESSED_TOTAL, 4096 + ordinal*16 + 2)
        try:
            row, size=build_evidence(raw,key,packages[key],scopes[key],key in EXTRA,EXPANDED_TOTAL-expanded)
        except EvidenceRefused as exc:
            raise EvidenceRefused(4096 + ordinal*16 + exc.category) from None
        except (InputError,tarfile.TarError,zlib.error,EOFError):
            raise EvidenceRefused(4096 + ordinal*16 + 2) from None
        except Exception:
            raise EvidenceRefused(4096 + ordinal*16 + 6) from None
        expanded+=size
        result.append(row)
    document={"graph_sha256":GRAPH_SHA,"lock_sha256":LOCK_SHA,"target":"x86_64-pc-windows-msvc",
              "local_build_sha256":LOCAL_BUILD,"observed_archive_count":len(result),
              "review_status":"HASH_ONLY_NOT_BEHAVIOR_AUDIT","compile_and_hook_execution":"NOT_RUN",
              "packages":result}
    artifact=(json.dumps(document,sort_keys=True,separators=(",",":"),ensure_ascii=True)+"\n").encode("ascii")
    check(len(artifact)<=REPORT_MAX, 35)
    out.mkdir()
    with (out/"windows-hook-provenance.json").open("xb") as target:
        target.write(artifact)
    with (out/"windows-hook-provenance.json.sha256").open("xb") as target:
        target.write((sha256(artifact).hexdigest()+"  windows-hook-provenance.json\n").encode("ascii"))

if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except EvidenceRefused as exc:
        sys.exit(exc.category)
    except Exception:
        sys.exit(36)
