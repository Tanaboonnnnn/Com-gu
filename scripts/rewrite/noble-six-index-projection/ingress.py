#!/usr/bin/python3
"""Proposed one-shot ingress. Runs only after separate approved dispatch."""
import hashlib
import http.client
import json
import os
import pathlib
import re
import ssl
import stat
import sys
import time
import types

HOST = "snapshot.ubuntu.com"
IMAGE = "20261129.29.1"
CAFILE = "/etc/ssl/certs/ca-certificates.crt"
MODULE_SHA = "b5889b6c1ce470b221220201376bf29413e91fd17f825974ab9767cf24940dcc"
MODE = "--approved-six-packages-index-metadata-only"
# Fixed scope and order from reviewed signed-witness receipts; no discovery.
ROOT = "/ubuntu/20261221T000000Z/dists/"
WANTED = (
    (ROOT+"noble/main/binary-amd64/Packages.xz",1401160,"2a6a199e1031a5c279cb346646d594993f35b1c03dd4a82aaa0323980dd92451"),
    (ROOT+"noble/universe/binary-amd64/Packages.xz",15037908,"ba9057fa1b91438cc8a1d26808d00c85389fe101d0c1496254df97236405599a"),
    (ROOT+"noble-updates/main/binary-amd64/Packages.xz",1554384,"ea0b9a7c2e73e14d1cadeb6024a7c103ed1187396a209b717965527c63532801"),
    (ROOT+"noble-updates/universe/binary-amd64/Packages.xz",1760584,"5984d1a3917eeac914b5f8f3bd5b2fd01b7952f04852837790a132e01354159e"),
    (ROOT+"noble-security/main/binary-amd64/Packages.xz",1315752,"bbf90267c1264ce8aeddfd326852d6e6e7da48f73ee9b8b4cb74844d931aa727"),
    (ROOT+"noble-security/universe/binary-amd64/Packages.xz",1292184,"d80d18dd19c1b2afca4b1ff72bfcf6926f8dd834e9b9d637fa2ee02876bab688"),
)
TOTAL = 22361972
CHUNK = 65536
RECEIPT_CAP = 98304


class Rejected(ValueError):
    pass


def need(condition, label):
    if not condition:
        raise Rejected(label)


def read_projector():
    p = pathlib.Path(__file__).with_name("index_receipts.py")
    fd = os.open(p,os.O_RDONLY|os.O_CLOEXEC|os.O_NOFOLLOW|os.O_NONBLOCK)
    with os.fdopen(fd,"rb",buffering=0) as f:
        st = os.fstat(f.fileno())
        need(stat.S_ISREG(st.st_mode) and 0<st.st_size<=32768,"PROJECTOR_FILE_LIMIT")
        b=f.read(32769)
    need(len(b)==st.st_size and hashlib.sha256(b).hexdigest()==MODULE_SHA,"PROJECTOR_DIGEST")
    name="_noble_six_reviewed_index_projector"
    need(name not in sys.modules,"PROJECTOR_ALREADY_LOADED")
    m=types.ModuleType(name)
    m.__file__="reviewed/index_receipts.py"
    sys.modules[name]=m
    exec(compile(b,m.__file__,"exec"),vars(m))
    need(tuple((p.url,p.size,p.sha256) for p in m.PINS) ==
         tuple(("https://"+HOST+path,n,h) for path,n,h in WANTED) and
         m.TOTAL_COMPRESSED==TOTAL,"PROJECTOR_SCOPE")
    return m


def check_headers(r, expected):
    need(r.status==200,"NON_200_NO_REDIRECT_OR_RETRY")
    header={}
    for name,value in r.getheaders():
        k=name.lower()
        if k in ("content-length","content-encoding","transfer-encoding","content-range"):
            need(k not in header,"DUPLICATE_FRAMING_HEADER")
            header[k]=value.strip().lower()
    need(header.get("content-encoding","identity")=="identity","ENCODING_NOT_IDENTITY")
    # Require known fixed length up front. Do not ask for a sentinel byte,
    # stream chunked input, assemble ranges, or run a separate HEAD.
    need("transfer-encoding" not in header and "content-range" not in header,"UNSUPPORTED_FRAMING")
    length=header.get("content-length","")
    need(bool(re.fullmatch(r"[0-9]{1,8}",length)) and int(length)==expected,"UNEXPECTED_CONTENT_LENGTH")


def read_exact(r, expected, until):
    got=bytearray()
    sha=hashlib.sha256()
    while len(got)<expected:
        need(time.monotonic()<until,"HTTP_DEADLINE")
        ask=min(CHUNK,expected-len(got))
        part=r.read1(ask)
        need(type(part) is bytes and 0<len(part)<=ask,"HTTP_SHORT_OR_EXCESS")
        got.extend(part)
        sha.update(part)
    # No body read past the known signed size. No redirect/second request.
    return bytes(got),sha.hexdigest()


def fetch_one(pin, total_deadline):
    need(pin in WANTED,"OUT_OF_SCOPE_INDEX")
    p,expected,h=pin
    until=min(total_deadline,time.monotonic()+18)
    need(time.monotonic()<until,"HTTP_TOTAL_DEADLINE")
    tls=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.minimum_version=ssl.TLSVersion.TLSv1_2
    tls.load_verify_locations(cafile=CAFILE)
    conn=http.client.HTTPSConnection(HOST,443,context=tls,timeout=6)
    try:
        conn.request("GET",p,headers={"Accept-Encoding":"identity","Connection":"close"})
        with conn.getresponse() as r:
            check_headers(r,expected)
            raw,observed=read_exact(r,expected,until)
            need(time.monotonic()<until,"HTTP_DEADLINE")
            need(len(raw)==expected and observed==h,"INDEX_DIGEST")
            return raw
    finally:
        conn.close()


def receive_and_project(projector):
    need(len(WANTED)==6 and sum(i[1] for i in WANTED)==TOTAL,"UNREVIEWED_FIXED_SCOPE")
    data=[]
    aggregate=0
    deadline=time.monotonic()+105
    for step,pin in enumerate(WANTED,1):
        try:
            body=fetch_one(pin,deadline)
            aggregate+=len(body)
            need(len(body)==pin[1] and aggregate<=TOTAL,"COMPRESSED_TOTAL")
            data.append(body)
        except Rejected as e:
            raise Rejected(f"member-{step}::{e}") from None
        except Exception:
            # Never echo remote headers, URL errors, or opaque records.
            raise Rejected(f"member-{step}::LOCAL_OR_TRANSPORT_ERROR") from None
    need(aggregate==TOTAL,"COMPRESSED_TOTAL")
    # No decoded record can be exposed if any prior acquisition failed.
    # The pinned projector rechecks every compressed SHA/size before any XZ.
    try:
        return projector.project(tuple(data))
    except projector.Rejected as e:
        label=str(e)
        if not re.fullmatch(r"[A-Z_]{1,64}",label):
            label="REJECTED"
        raise Rejected("projection::"+label) from None


def main():
    stage="guard"
    try:
        commit=os.getenv("NOBLE_SIX_REVIEWED_COMMIT","")
        need(sys.argv==[sys.argv[0],MODE] and os.getuid()!=0 and
             os.getenv("NOBLE_SIX_REVIEWED_IMAGE")==IMAGE and
             bool(re.fullmatch(r"[0-9a-f]{40}",commit)),"UNREVIEWED_ENTRY")
        stage="projector"
        projector=read_projector()
        stage="index"
        result=receive_and_project(projector)
        stage="receipt"
        receipt=json.dumps({"status":"SIX_PINNED_INDEXES_METADATA_ONLY",
                            "reviewed_commit":commit,"image":IMAGE,
                            "observed_compressed_total":TOTAL,"projection":result},
                           separators=(",",":"),sort_keys=True)
        need(len(receipt.encode("ascii"))<=RECEIPT_CAP,"OUTPUT_LIMIT")
        print(receipt)
        return 0
    except Rejected as e:
        label=str(e)
        reason=label if re.fullmatch(r"(?:(?:member-[1-6]|projection)::)?[A-Z_]{1,64}",label) else "UNCLASSIFIED"
        print(f"NO_SIX_INDEX_RECEIPT::{stage}::{reason}",file=sys.stderr)
        return 1
    except Exception:
        # Projector errors are limited to codes, never echo package data.
        print(f"NO_SIX_INDEX_RECEIPT::{stage}::PROJECTION_OR_LOCAL_ERROR",file=sys.stderr)
        return 1


if __name__=="__main__":
    sys.exit(main())
