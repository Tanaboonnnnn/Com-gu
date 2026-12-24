#!/usr/bin/python3
"""Candidate-only caller. Do not launch without separate exact run approval."""
import datetime as dt
import hashlib
import http.client
import json
import os
import pathlib
import re
import resource
import ssl
import stat
import subprocess
import sys
import tempfile
import time
import types

HOST = "snapshot.ubuntu.com"
IMAGE = "20261129.29.1"
SIGNER = "F6ECB3762474EDA9D21B7022871920D1991BC93C"
KEYRING = "/usr/share/keyrings/ubuntu-archive-keyring.gpg"
KEYRING_SHA = "80a36b0a6de2f69f49d2df75ef473ccde121e9e190b9ea01d20a4f63778d5c31"
CA = "/etc/ssl/certs/ca-certificates.crt"
POLICY_SHA = "c20d79cb71496123a3b879e9c12c8aa52c8ff765077f902cd5e5e0851c6d3b85"
ORDER = ("noble", "noble-updates")
PATHS = (
    "/ubuntu/20261221T000000Z/dists/noble/InRelease",
    "/ubuntu/20261221T000000Z/dists/noble-updates/InRelease",
)
MAX = 512 * 1024
STATUS_MAX = 32 * 1024
MODE = "--approved-noble-base-updates-envelope-pair-only"


class Reject(ValueError):
    pass


class Stage(Reject):
    def __init__(self, suite, stage, reason):
        super().__init__(suite+"::"+stage+"::"+reason)


def need(ok, label):
    if not ok:
        raise Reject(label)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read_regular(path, cap):
    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb", buffering=0) as f:
        st = os.fstat(f.fileno())
        need(stat.S_ISREG(st.st_mode) and 0 < st.st_size <= cap, "FILE_LIMIT")
        data = f.read(cap+1)
    need(len(data) == st.st_size <= cap, "FILE_CHANGED_OR_TOO_BIG")
    return data


def load_verified_policy():
    data = read_regular(pathlib.Path(__file__).with_name("policy.py"), 32768)
    need(sha(data) == POLICY_SHA, "UNREVIEWED_POLICY_BYTES")
    name = "_reviewed_noble_base_updates_policy"
    need(name not in sys.modules, "POLICY_ALREADY_LOADED")
    m = types.ModuleType(name)
    m.__file__ = "reviewed/policy.py"
    sys.modules[name] = m  # dataclass resolves its trusted module metadata here.
    exec(compile(data, m.__file__, "exec"), vars(m))
    need(tuple(p.value for p in m.FIXED_ORDINAL) == ORDER and
         tuple(m.FIXED_URL[p] for p in m.FIXED_ORDINAL) == tuple("https://"+HOST+k for k in PATHS) and
         m.KEY == SIGNER and m.BYTE_LIMIT == MAX, "POLICY_SCOPE_MISMATCH")
    return m


def fetch(path):
    need(path in PATHS, "UNAPPROVED_PATH")
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_verify_locations(cafile=CA)
    conn = http.client.HTTPSConnection(HOST, 443, context=tls, timeout=6)
    deadline = time.monotonic()+18
    try:
        conn.request("GET", path, headers={"Accept-Encoding":"identity","Connection":"close"})
        with conn.getresponse() as r:
            need(r.status == 200, "NON_200_NO_REDIRECT_OR_RETRY")
            metadata = {}
            for k,v in r.getheaders():
                k = k.lower()
                if k in ("content-encoding","content-length","transfer-encoding"):
                    need(k not in metadata, "DUPLICATE_FRAMING_HEADER")
                    metadata[k] = v.strip().lower()
            length = metadata.get("content-length")
            transfer = metadata.get("transfer-encoding")
            need(metadata.get("content-encoding","identity") == "identity", "HTTP_COMPRESSION")
            need(transfer is None or (transfer == "chunked" and length is None), "HTTP_FRAMING")
            need(length is None or bool(re.fullmatch(r"[0-9]{1,7}",length)) and
                 0 < int(length) <= MAX, "HTTP_LENGTH")
            out = bytearray()
            while True:
                need(time.monotonic()<deadline, "HTTP_DEADLINE")
                block = r.read1(min(65536, MAX-len(out)+1))
                if not block:
                    break
                out.extend(block)
                need(len(out)<=MAX, "HTTP_BYTE_CAP")
            need(out and (length is None or len(out)==int(length)), "HTTP_TRUNCATED")
            return bytes(out)
    finally:
        conn.close()


def parse_status(data, cutoff):
    need(0 < len(data)<=STATUS_MAX, "STATUS_LIMIT")
    only = ("NEWSIG","KEY_CONSIDERED","SIG_ID","GOODSIG","VALIDSIG","PLAINTEXT","PLAINTEXT_LENGTH")
    new = good = 0
    valid = []
    for line in data.decode("ascii","replace").splitlines():
        bits = line.split()
        need(len(bits)>=2 and bits[0]=="[GNUPG:]" and bits[1] in only, "NEGATIVE_OR_UNKNOWN_GPG_STATUS")
        op, v = bits[1], bits[2:]
        if op == "NEWSIG":
            new += 1
        elif op == "KEY_CONSIDERED":
            need(v==[SIGNER,"0"], "UNEXPECTED_KEY_CONSIDERED")
        elif op == "GOODSIG":
            need(v and v[0] in (SIGNER,SIGNER[-16:]), "UNEXPECTED_GOOD_SIGNATURE")
            good += 1
        elif op == "VALIDSIG":
            need(len(v) in (9,10) and v[0]==SIGNER and (len(v)==9 or v[9]==SIGNER),
                 "UNEXPECTED_SIGNER")
            need(v[6]=="1" and v[7] in ("8","9","10") and v[8]=="01", "SIGNATURE_ALGORITHM")
            need(bool(re.fullmatch(r"[0-9]{1,10}",v[2])) and bool(re.fullmatch(r"[0-9]{1,10}",v[3])),
                 "SIGNATURE_EPOCH")
            stamped = dt.datetime.fromtimestamp(int(v[2]),dt.timezone.utc)
            need(stamped.strftime("%Y-%m-%d")==v[1], "SIGNATURE_DATE")
            need(v[3]=="0" or dt.datetime.fromtimestamp(int(v[3]),dt.timezone.utc)>cutoff,
                 "SIGNATURE_EXPIRED_AT_CUTOFF")
            valid.append(stamped)
    need(new==good==len(valid)==1, "SIGNATURE_COUNT")
    return valid[0]


def child_limits():
    resource.setrlimit(resource.RLIMIT_FSIZE,(MAX,MAX))
    resource.setrlimit(resource.RLIMIT_CPU,(4,4))
    memory = 192*1024*1024
    resource.setrlimit(resource.RLIMIT_AS,(memory,memory))


def require_clear_signed_frame(raw):
    # GPG authenticates cleartext, not arbitrary bytes appended to an armor file.
    # Refuse second envelopes and nonempty trailing content; the raw hash still
    # records the exact response bytes, including permissible final newline(s).
    pieces = raw.split(b"\n")
    lines = [line.removesuffix(b"\r") if i+1<len(pieces) else line
             for i,line in enumerate(pieces)]
    while lines and not lines[-1]:
        lines.pop()
    begin = b"-----BEGIN PGP SIGNED MESSAGE-----"
    sig = b"-----BEGIN PGP SIGNATURE-----"
    end = b"-----END PGP SIGNATURE-----"
    need(bool(lines) and lines[0]==begin and lines[-1]==end and
         lines.count(begin)==1 and lines.count(sig)==1 and lines.count(end)==1,
         "CLEAR_SIGNATURE_FRAME")


def verified_bytes(policy, pocket_dir, raw, keyring):
    # All paths in a new owner-only directory; no external keys or verifier options.
    need(type(raw) is bytes and 0<len(raw)<=MAX and sha(keyring)==KEYRING_SHA, "VERIFIER_INPUT")
    require_clear_signed_frame(raw)
    (pocket_dir/"signed").write_bytes(raw)
    (pocket_dir/"keyring.gpg").write_bytes(keyring)
    clear_path = pocket_dir/"clear"
    with (pocket_dir/"status").open("xb") as status:
        try:
            child=subprocess.run(
                ["/usr/bin/gpgv","--homedir",str(pocket_dir),"--keyring",str(pocket_dir/"keyring.gpg"),
                 "--status-fd","1","--output",str(clear_path),str(pocket_dir/"signed")],
                stdin=subprocess.DEVNULL,stdout=status,stderr=subprocess.DEVNULL,cwd=pocket_dir,
                env={"PATH":"/usr/bin:/bin","LC_ALL":"C","HOME":str(pocket_dir),"TMPDIR":str(pocket_dir)},
                timeout=8,preexec_fn=child_limits,close_fds=True,
            )
        except subprocess.TimeoutExpired:
            raise Reject("VERIFIER_TIMEOUT") from None
    need(child.returncode==0, "GPGV_REJECTED")
    signed_at = parse_status(read_regular(pocket_dir/"status",STATUS_MAX),policy.CUTOFF)
    clear = read_regular(clear_path,MAX)
    record = policy.TrustedVerifierResult(SIGNER,1,signed_at,sha(keyring),sha(raw),sha(clear))
    return clear,record


def run_pair(policy, scratch, keyring):
    results = []
    for pocket,path in zip(policy.FIXED_ORDINAL,PATHS,strict=True):
        # Staging before the request allows a storage failure to stop without any GET.
        phase = "scratch"
        try:
            owned = scratch/pocket.value
            owned.mkdir(mode=0o700)
            phase = "https"
            raw = fetch(path)
            phase = "signature"
            clear,record = verified_bytes(policy,owned,raw,keyring)
            phase = "projection"
            results.append(policy.project(pocket,raw,clear,record))
        except (Reject,policy.Rejected) as e:
            # Only internal constant labels; never emit raw input or exception detail.
            detail = str(e)
            if not re.fullmatch(r"[A-Z_]{1,64}",detail):
                detail = "UNEXPECTED_REJECTION"
            raise Stage(pocket.value,phase,detail) from None
        except Exception:
            raise Stage(pocket.value,phase,"LOCAL_OR_TRANSPORT_ERROR") from None
    return results


def main():
    stage = "guard"
    try:
        need(sys.argv==[sys.argv[0],MODE], "EXPLICIT_MODE_REQUIRED")
        commit = os.environ.get("NOBLE_PAIR_REVIEWED_COMMIT","")
        need(os.getuid()!=0 and os.environ.get("NOBLE_PAIR_REVIEWED_IMAGE")==IMAGE and
             bool(re.fullmatch(r"[0-9a-f]{40}",commit)), "UNREVIEWED_RUN")
        os.umask(0o077)
        stage = "policy"
        policy=load_verified_policy()
        need(dt.datetime.now(dt.timezone.utc)>=policy.CUTOFF, "FUTURE_CUTOFF")
        stage = "keyring"
        keyring = read_regular(KEYRING,256*1024)
        need(sha(keyring)==KEYRING_SHA, "REVIEWED_STOCK_KEYRING_MISMATCH")
        stage = "scratch"
        with tempfile.TemporaryDirectory(prefix="noble-envelope-pair-") as d:
            projected=run_pair(policy,pathlib.Path(d),keyring)
        stage = "receipt"
        out=json.dumps({"status":"SIGNED_TWO_POCKET_ENVELOPES_ONLY","reviewed_commit":commit,
                        "image":IMAGE,"pockets_in_order":projected},
                       sort_keys=True,separators=(",",":"))
        need(len(out.encode())<8192,"OUTPUT_LIMIT")
        print(out)
        return 0
    except Stage as e:
        print("NO_ENVELOPE_PAIR::"+str(e),file=sys.stderr)
        return 1
    except Reject as e:
        print("NO_ENVELOPE_PAIR::"+stage+"::"+str(e),file=sys.stderr)
        return 1
    except Exception:
        print("NO_ENVELOPE_PAIR::"+stage+"::LOCAL_ERROR",file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
