#!/usr/bin/python3
"""Proposed single signed InRelease witness. NOT a dependency or installation probe."""
import datetime as dt
import hashlib
import http.client
import json
import os
import re
import resource
import signal
import ssl
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HOST = "snapshot.ubuntu.com"
STAMP = "20261221T000000Z"
PATH = f"/ubuntu/{STAMP}/dists/noble-security/InRelease"
CUTOFF = dt.datetime(2026, 12, 21, tzinfo=dt.timezone.utc)
SIGNER = "F6ECB3762474EDA9D21B7022871920D1991BC93C"
KEYRING = "/usr/share/keyrings/ubuntu-archive-keyring.gpg"
CAFILE = "/etc/ssl/certs/ca-certificates.crt"
IMAGE = "20261129.29.1"
MAX = 512 * 1024
STATUS_MAX = 32 * 1024
WANTED = ("main/binary-amd64/Packages.xz", "universe/binary-amd64/Packages.xz")


class Reject(Exception):
    pass


def need(condition, label):
    if not condition:
        raise Reject(label)


def sha(b):
    return hashlib.sha256(b).hexdigest()


def bounded_regular(name, limit):
    fd = os.open(name, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb", buffering=0) as f:
        meta = os.fstat(f.fileno())
        need(stat.S_ISREG(meta.st_mode) and 0 < meta.st_size <= limit, "INVALID_FILE")
        data = f.read(limit + 1)
    need(meta.st_size == len(data) <= limit, "FILE_CHANGED_OR_TOO_BIG")
    return data


def fetch():
    # HTTPS only; no proxy discovery, urllib redirects, client auth, SSLKEYLOGFILE,
    # SSL_CERT_FILE/DIR override, netrc, or credential/third-party service.
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_verify_locations(cafile=CAFILE)
    deadline = time.monotonic() + 20
    with_https = http.client.HTTPSConnection(HOST, 443, timeout=6, context=tls)
    try:
        with_https.request("GET", PATH, headers={"Accept-Encoding":"identity", "Connection":"close"})
        with with_https.getresponse() as r:
            need(r.status == 200, "NON_200_NO_REDIRECT")
            first = {}
            for key, val in r.getheaders():
                key = key.lower()
                if key in ("content-encoding", "transfer-encoding", "content-length"):
                    need(key not in first, "DUPLICATE_HTTP_HEADER")
                    first[key] = val.strip().lower()
            c, e = first.get("content-length"), first.get("transfer-encoding")
            need(first.get("content-encoding", "identity") == "identity", "HTTP_COMPRESSION")
            need(e is None or (e == "chunked" and c is None), "HTTP_FRAMING")
            need(c is None or re.fullmatch(r"[0-9]{1,7}", c) and 0 < int(c) <= MAX, "HTTP_LENGTH")
            out = bytearray()
            while True:
                need(time.monotonic() < deadline, "HTTP_DEADLINE")
                block = r.read1(min(65536, MAX - len(out) + 1))
                if not block:
                    break
                out.extend(block)
                need(len(out) <= MAX, "HTTP_BYTE_CAP")
            need(out and (c is None or len(out) == int(c)), "HTTP_TRUNCATED")
            return bytes(out)
    finally:
        with_https.close()


def unpack_status(data):
    good = []
    for line in data.decode("ascii", "replace").splitlines():
        bits = line.split()
        need(len(bits) >= 2 and bits[0] == "[GNUPG:]", "SIGNATURE_STATUS_FORMAT")
        if bits[1] in ("BADSIG","ERRSIG","NO_PUBKEY","EXPKEYSIG","REVKEYSIG","EXPSIG","KEYEXPIRED","SIGEXPIRED","KEYREVOKED","NODATA","FAILURE","BADARMOR"):
            raise Reject("GPGV_NEGATIVE_STATUS")
        if bits[1] == "VALIDSIG":
            # GnuPG DETAILS: signer, date, timestamp, expires, version, reserved,
            # public-key algo, hash algo, signature class, optional primary fpr.
            args = bits[2:]
            need(len(args) in (9, 10) and args[0] == SIGNER and (len(args)==9 or args[9]==SIGNER),
                 "UNEXPECTED_ARCHIVE_SIGNER")
            need(args[6] == "1" and args[7] in ("8","9","10") and args[8] == "01",
                 "UNEXPECTED_SIGNATURE_ALGORITHM")
            need(re.fullmatch(r"[0-9]{1,10}", args[2]), "SIGNATURE_EPOCH")
            signed = dt.datetime.fromtimestamp(int(args[2]), dt.timezone.utc)
            need(dt.timedelta() <= CUTOFF - signed <= dt.timedelta(hours=48), "SIGNATURE_TIME")
            good.append(signed)
    need(len(good)==1, "SIGNATURE_COUNT")
    return good[0]


def limits():
    # Hard kernel file-size limits before output collection; stderr never saved.
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX,MAX))
    resource.setrlimit(resource.RLIMIT_CPU, (4,4))
    resource.setrlimit(resource.RLIMIT_AS, (192*1024*1024,)*2)


def verified_payload(where, signed, archive):
    (where/"source.InRelease").write_bytes(signed)
    (where/"trusted.gpg").write_bytes(archive)
    plaintext = where/"release"
    with (where/"gpg.status").open("xb") as status:
        p = subprocess.Popen(["/usr/bin/gpgv", "--homedir", str(where), "--keyring",
                str(where/"trusted.gpg"), "--status-fd", "1", "--output", str(plaintext),
                str(where/"source.InRelease")], stdin=subprocess.DEVNULL, stdout=status,
                stderr=subprocess.DEVNULL, cwd=where, env={"PATH":"/usr/bin:/bin","LC_ALL":"C","HOME":str(where)},
                start_new_session=True, preexec_fn=limits)
        try:
            code = p.wait(timeout=8)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait(timeout=2)
            raise Reject("GPGV_TIMEOUT") from None
    need(code==0, "GPGV_REJECTED")
    ts = unpack_status(bounded_regular(where/"gpg.status", STATUS_MAX))
    return bounded_regular(plaintext, MAX), ts


def datestr(raw):
    need(re.fullmatch(r"[A-Z][a-z]{2}, [0-9]{1,2} [A-Z][a-z]{2} [0-9]{4} \d\d:\d\d:\d\d (UTC|GMT|\+0000)", raw),
         "DATE_FORMAT")
    date = dt.datetime.strptime(raw.split(" ")[0]+ " " +raw.split(" ",1)[1].rsplit(" ",1)[0], "%a, %d %b %Y %H:%M:%S")
    need(date.strftime("%a") == raw[:3], "DATE_WEEKDAY")
    return date.replace(tzinfo=dt.timezone.utc)


def release(payload, signing_time):
    body = payload.decode("utf-8", "strict")
    need(not any(ord(ch)<32 and ch not in "\n\r\t" for ch in body), "UNEXPECTED_CONTROL_CHARACTER")
    fields = {}
    key = None
    section_ended = False
    lines = body.split("\n")
    for i, raw_line in enumerate(lines):
        line = raw_line.removesuffix("\r") if i+1<len(lines) else raw_line
        need(len(line)<=4096, "LINE_LENGTH")
        need("\r" not in line, "BARE_CR")
        if not line.strip(" \t"):
            section_ended = section_ended or bool(fields)
            continue
        need(not section_ended, "MULTIPLE_RELEASE_SECTIONS")
        if line.startswith((" ", "\t")):
            need(key is not None and key in ("SHA256","MD5Sum","SHA1","SHA512","Description"), "INVALID_CONTINUATION")
            fields[key].append(line if key=="SHA256" else line.strip())
        else:
            k, colon, v = line.partition(":")
            need(colon and re.fullmatch(r"[A-Za-z0-9-]{1,64}",k) and k.lower() not in fields, "DUPLICATE_OR_INVALID_FIELD")
            key = k
            fields[key.lower()] = [v.strip(" \t") if key=="SHA256" else v.strip()]
            # Match signed Release field spelling exactly after duplicate checks.
            if k != k.lower():
                fields[k] = fields[k.lower()]
    def one(name, default=None):
        vals=fields.get(name)
        if vals is None: return default
        need(len(vals)==1 and vals[0], "INVALID_SINGLE_VALUE")
        return vals[0]
    need((one("Origin"),one("Label"),one("Suite"),one("Codename"),one("Version")) ==
         ("Ubuntu","Ubuntu","noble-security","noble","24.04"), "RELEASE_IDENTITY")
    published = datestr(one("Date",""))
    need(dt.timedelta() <= CUTOFF-published <= dt.timedelta(hours=48) and
         published <= signing_time + dt.timedelta(minutes=5), "RELEASE_TIME")
    expiry = one("Valid-Until")
    if expiry is not None:
        exp = datestr(expiry)
        need(published <= CUTOFF <= exp, "NOT_VALID_AT_FROZEN_CUTOFF")
    need({"main","universe"} <= set(one("Components","").split()) and
         "amd64" in one("Architectures","").split(),"ARCHITECTURE_COMPONENT")
    hashes = fields.get("SHA256",[])
    need(hashes and hashes[0]=="" and len(hashes)<10000,"SHA256_SECTION")
    found = {}
    opaque_rows = 0
    for line in hashes[1:]:
        # The complete Release was authenticated, but this is only a projection.
        # A literal mention of a wanted path must be one unambiguous exact record.
        # Other rows are opaque text: never parse or follow their filenames.
        mentioned = [name for name in WANTED if name in line]
        if not mentioned:
            opaque_rows += 1
            continue
        need(len(mentioned)==1, "WANTED_INDEX_RECORD")
        key = mentioned[0]
        m=re.fullmatch(r"[ \t]+([0-9A-Fa-f]{64})[ \t]+([0-9]{1,13})[ \t]+"
                       +re.escape(key)+r"[ \t]*",line)
        need(m is not None,"WANTED_INDEX_RECORD")
        need(key not in found,"DUPLICATE_WANTED_INDEX")
        digest,n=m.groups()
        need(0<int(n)<32*1024*1024,"INDEX_SIZE_NOT_SUITABLE")
        found[key]={"sha256_from_release":digest,"bytes_from_release":int(n)}
    need(set(found)==set(WANTED),"MISSING_ADVERTISED_INDEX")
    return {"published":published.isoformat(),"valid_until":expiry,
            "historical_validity":"SIGNED_CUTOFF_CHECKED" if expiry is not None else "VALID_UNTIL_NOT_PUBLISHED",
            "sha256_projection":"TWO_EXACT_PATHS_ONLY","opaque_sha256_rows":opaque_rows,
            "advertised_indexes_not_fetched":found}


def main():
    stage = "guard"
    try:
        need(sys.argv==[sys.argv[0],"--approved-inrelease-witness-only"], "EXPLICIT_MANUAL_ENTRY_ONLY")
        need(os.getuid()!=0 and os.environ.get("WITNESS_REVIEWED_IMAGE")==IMAGE and
             re.fullmatch(r"[0-9a-f]{40}",os.environ.get("WITNESS_REVIEWED_COMMIT","")),"UNREVIEWED_BASE")
        need(dt.datetime.now(dt.timezone.utc)>=CUTOFF,"FUTURE_CUTOFF")
        os.umask(0o077)
        stage = "keyring"
        keys=bounded_regular(KEYRING,256*1024)
        with tempfile.TemporaryDirectory(prefix="noble-witness-") as d:
            stage = "https"
            signed=fetch()
            stage = "signature"
            payload, signed_at=verified_payload(Path(d),signed,keys)
            stage = "identity"
            report=release(payload,signed_at)
        stage = "receipt"
        receipt={"status":"SIGNED_ARCHIVE_WITNESS_ONLY", "not_an_immutable_pin":True,
                 "snapshot_requested":STAMP,"url":"https://"+HOST+PATH,"suite":"noble-security","arch":"amd64",
                 "signature_fingerprint":SIGNER,"signed_at":signed_at.isoformat(),"keyring_bytes_sha256":sha(keys),
                 "inrelease_bytes_sha256":sha(signed),"verified_payload_sha256":sha(payload),"inrelease_bytes":len(signed),
                 "tested_on_image":IMAGE,"reviewed_commit":os.environ["WITNESS_REVIEWED_COMMIT"],
                 "dpkg_status":"NOT_ACCESSED","essential_protected":"NOT_ASSESSED","solver":"NOT_RUN",
                 "build_install_release":"NOT_RUN", **report}
        out=json.dumps(receipt,sort_keys=True,separators=(",",":"))
        need(len(out)<8192, "RECEIPT_SIZE")
        print(out)
    except Exception as e:
        label=str(e) if isinstance(e,Reject) else type(e).__name__
        print(f"NO_WITNESS::{stage}::{label}",file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
