"""No network/APT/I/O: bounded receipts from six independently pinned index bytes."""
from dataclasses import dataclass
import hashlib
import json
import lzma
import re
import time

BASE = "https://snapshot.ubuntu.com/ubuntu/20261221T000000Z/dists/"
SNAPSHOT = "20261221T000000Z"
SEED = "libwebkit2gtk-4.1-dev"
WANTED = frozenset((SEED, "libjavascriptcoregtk-4.1-dev", "libgtk-3-dev",
                    "libcairo2-dev", "libglib2.0-dev", "libsoup-3.0-dev"))
# SHA-256 of corresponding signed InRelease bytes, independently reviewed
# on GitHub Actions; these are provenance pins, not files retrieved by this module.
RELEASES = (
    ("noble", 50895809458, 157103389914, "cdb2f31d809f589719a53c6ad15f255b27569c4059542ada282aaa21b8e164b0"),
    ("noble-updates", 50895809458, 157103389914, "d71ab8f05fcdcf799ad9cc912e53a48c7aff0557624df08172f614b6bbfab26c"),
    ("noble-security", 50891705072, 157089373392, "df87ee63b43c05b0f26fb0ed088a37e9b7e927ee667d4c3934e399ded20470f5"),
)
M = 1024 * 1024
CHUNK = 65536
XZ_MEMORY = 96*M
MEMBER_DECODED = 160*M
TOTAL_DECODED = 320*M
MAX_LINE = 8192
MAX_RECORD = 131072
MAX_FIELD = 2048
MAX_SELECTED = 48
MAX_RECEIPT = 98304
# Resource limits are project bounds, not claims about actual historical output.
MEMBER_SECONDS = 24
TOTAL_SECONDS = 96
MEMBER_CPU = 8
TOTAL_CPU = 30

RELATIONS = ("depends","pre-depends","provides","breaks","conflicts","replaces")
CHECK_FIELDS = ("package","version","architecture","source","multi-arch","priority",
                "essential","protected") + RELATIONS
NAME = re.compile(rb"[A-Za-z0-9-]{1,64}")


@dataclass(frozen=True)
class Pin:
    release_slot: int
    component: str
    size: int
    sha256: str

    @property
    def suite(self):
        return RELEASES[self.release_slot][0]

    @property
    def url(self):
        return BASE+self.suite+"/"+self.component+"/binary-amd64/Packages.xz"


PINS = (
    Pin(0,"main",1401160,"2a6a199e1031a5c279cb346646d594993f35b1c03dd4a82aaa0323980dd92451"),
    Pin(0,"universe",15037908,"ba9057fa1b91438cc8a1d26808d00c85389fe101d0c1496254df97236405599a"),
    Pin(1,"main",1554384,"ea0b9a7c2e73e14d1cadeb6024a7c103ed1187396a209b717965527c63532801"),
    Pin(1,"universe",1760584,"5984d1a3917eeac914b5f8f3bd5b2fd01b7952f04852837790a132e01354159e"),
    Pin(2,"main",1315752,"bbf90267c1264ce8aeddfd326852d6e6e7da48f73ee9b8b4cb74844d931aa727"),
    Pin(2,"universe",1292184,"d80d18dd19c1b2afca4b1ff72bfcf6926f8dd834e9b9d637fa2ee02876bab688"),
)
TOTAL_COMPRESSED = 22361972


class Rejected(ValueError):
    pass


def need(condition, label):
    if not condition:
        raise Rejected(label)


def bound(time_limit,cpu_limit):
    need(time.monotonic()<time_limit, "DEADLINE")
    need(time.process_time()<cpu_limit, "CPU_BUDGET")


def authenticate(compressed, pin):
    need(type(compressed) is bytes and len(compressed)==pin.size, "COMPRESSED_SIZE")
    actual = hashlib.sha256(compressed).hexdigest()
    need(actual==pin.sha256, "COMPRESSED_SHA256")
    return actual


def chunks_xz(data,limit,deadline,cpu_limit):
    """One XZ stream; cap both liblzma dictionary memory and expanded output."""
    decoder=lzma.LZMADecompressor(format=lzma.FORMAT_XZ,memlimit=XZ_MEMORY)
    offset=total=0
    while not decoder.eof:
        bound(deadline,cpu_limit)
        if decoder.needs_input:
            need(offset<len(data),"XZ_TRUNCATED")
            incoming=data[offset:offset+CHUNK]
            offset+=len(incoming)
        else:
            incoming=b""
        try:
            out=decoder.decompress(incoming,max_length=min(CHUNK,limit-total+1))
        except lzma.LZMAError:
            raise Rejected("XZ_DECODE_OR_MEMORY_LIMIT") from None
        need(bool(incoming or out) or decoder.eof or decoder.needs_input,"XZ_PROGRESS")
        bound(deadline,cpu_limit)
        total+=len(out)
        need(total<=limit,"XZ_EXPANDED_LIMIT")
        if out:
            yield out
    need(total>0 and offset==len(data) and not decoder.unused_data,"XZ_STREAM_OR_TRAILING")
    need(decoder.check in (lzma.CHECK_CRC32,lzma.CHECK_CRC64,lzma.CHECK_SHA256),"XZ_CHECK")


def index_lines(blocks):
    tail = b""
    for block in blocks:
        pieces=(tail+block).split(b"\n")
        tail=pieces.pop()
        # A split CRLF can transiently hold one extra byte. It is valid only
        # when the next byte is LF; the complete-line/EOF checks enforce that.
        pending=int(tail.endswith(b"\r"))
        need(len(tail)<=MAX_LINE+pending,"INDEX_LINE_LIMIT")
        need(tail.find(b"\r",0,len(tail)-pending)<0,"INDEX_LINE_INVALID")
        for part in pieces:
            line=part.removesuffix(b"\r")
            need(len(line)<=MAX_LINE and b"\r" not in line and b"\0" not in line,"INDEX_LINE_INVALID")
            yield line
    if tail:
        need(b"\r" not in tail and b"\0" not in tail,"INDEX_LINE_INVALID")
        yield tail


def index_records(lines):
    rows=[]; size=0
    for line in lines:
        if not line.strip(b" \t"):
            if rows:
                yield rows
                rows=[];size=0
            continue
        size+=len(line)+1
        need(size<=MAX_RECORD and len(rows)<4096,"INDEX_RECORD_LIMIT")
        rows.append(line)
    if rows:
        yield rows


def field_header(row):
    if row.startswith((b" ",b"\t")):
        return None
    name, sep, value=row.partition(b":")
    if not sep or not NAME.fullmatch(name):
        return None
    return name.lower().decode("ascii"),value.strip(b" \t")


def selected_fields(rows):
    raw_names=[]
    for line in rows:
        h=field_header(line)
        if h and h[0]=="package":
            raw_names.append(h[1])
    target=[name for name in WANTED if name.encode() in raw_names]
    if not target:
        return None
    need(len(raw_names)==len(target)==1,"PACKAGE_NAME_AMBIGUOUS")
    architectures=[h[1] for row in rows if (h:=field_header(row)) and h[0]=="architecture"]
    need(len(architectures)==1 and architectures[0] in (b"amd64",b"all"),"PACKAGE_ARCHITECTURE")
    if architectures[0] != b"amd64":
        return None  # No arch-all query or closure claim in this scoped receipt.
    fields={}
    active=None
    for row in rows:
        if row.startswith((b" ",b"\t")):
            if active in fields:
                fields[active]+=b"\n"+row.lstrip(b" \t")
                need(len(fields[active])<=MAX_FIELD,"PACKAGE_FIELD_LIMIT")
            continue
        header=field_header(row)
        need(header is not None,"SELECTED_PACKAGE_FIELD")
        active,value=header
        if active in CHECK_FIELDS:
            need(active not in fields and len(value)<=MAX_FIELD,"DUPLICATE_OR_OVERSIZE_PACKAGE_FIELD")
            fields[active]=value
    for name in ("package","version","architecture"):
        need(bool(fields.get(name)) and b"\n" not in fields[name],"PACKAGE_IDENTITY_MISSING")
    try:
        parsed={k:v.decode("utf-8","strict") for k,v in fields.items()}
    except UnicodeDecodeError:
        raise Rejected("PACKAGE_FIELD_NON_ASCII") from None
    need(all(c in "\n\t" or 32<=ord(c)<127 for v in parsed.values() for c in v),"PACKAGE_FIELD_CONTROL")
    v=parsed["version"]
    need(parsed["package"]==target[0] and parsed["architecture"]=="amd64" and
         bool(re.fullmatch(r"[A-Za-z0-9.+:~\-]{1,256}",v)),"PACKAGE_TUPLE")
    for field in RELATIONS:
        v_rel=parsed.get(field,"")
        need(len(v_rel.split())<=256 and v_rel.count(",")+v_rel.count("|")<=128,"RELATION_TOKEN_BUDGET")
    for flag in ("essential","protected"):
        need(flag not in parsed or parsed[flag] in ("yes","no"),"PACKAGE_FLAG")
    return {"package":parsed["package"],"version":v,"architecture":parsed["architecture"],
            "source":parsed.get("source"),"multi_arch":parsed.get("multi-arch"),
            "essential":parsed.get("essential"),"protected":parsed.get("protected"),
            "priority":parsed.get("priority"),
            "declared_relations_not_solved":{k:parsed[k] for k in RELATIONS if k in parsed}}


def inspect_verified(data,pin,limit,deadline,cpu_limit):
    decoded = hashlib.sha256()
    length = 0
    def observe():
        nonlocal length
        for block in chunks_xz(data,limit,deadline,cpu_limit):
            length+=len(block)
            decoded.update(block)
            yield block
    matches=[]
    count=0
    identities=set()
    for stanza in index_records(index_lines(observe())):
        bound(deadline,cpu_limit)
        count+=1
        found=selected_fields(stanza)
        if found is None:
            continue
        key=tuple(found[x] for x in ("package","version","architecture"))
        need(key not in identities and len(matches)<MAX_SELECTED,"DUPLICATE_OR_MANY_TARGET_VERSIONS")
        identities.add(key)
        matches.append(found)
    suite, run, job, envelope_sha = RELEASES[pin.release_slot]
    return {"suite":suite,"component":pin.component,"index_url":pin.url,"signed_envelope_run":run,
            "signed_envelope_job":job,"signed_envelope_sha256":envelope_sha,"compressed_authenticated_bytes":len(data),
            "compressed_authenticated_sha256":pin.sha256,"decoded_observed_bytes":length,
            "decoded_observed_sha256_not_separately_signed":decoded.hexdigest(),
            "records_framed_count":count,"selected_records":matches}


def project(data):
    """Accept only ordered immutable bytes for the fixed six named indexes."""
    need(type(data) is tuple and len(data)==len(PINS)==6,"REQUIRED_SIX_INDEXES")
    need(all(type(b) is bytes and len(b)==p.size for b,p in zip(data,PINS,strict=True)) and
         sum(map(len,data))==TOTAL_COMPRESSED,"TOTAL_COMPRESSED_SIZE")
    deadline=time.monotonic()+TOTAL_SECONDS
    cpu_limit=time.process_time()+TOTAL_CPU
    for body,pin in zip(data,PINS,strict=True):
        bound(deadline,cpu_limit)
        authenticate(body,pin)  # Every compressed SHA must pass before any XZ decoder.
    members=[]
    remaining=TOTAL_DECODED
    available=set()
    count=0
    for zipped,pin in zip(data,PINS,strict=True):
        m=inspect_verified(zipped,pin,min(MEMBER_DECODED,remaining),
                           min(deadline,time.monotonic()+MEMBER_SECONDS),
                           min(cpu_limit,time.process_time()+MEMBER_CPU))
        remaining-=m["decoded_observed_bytes"]
        count+=len(m["selected_records"])
        need(count<=MAX_SELECTED,"TOTAL_SELECTED_RECORDS")
        for r in m["selected_records"]:
            available.add(r["package"])
        members.append(m)
    bound(deadline,cpu_limit)
    result={"status":"VERIFIED_SIX_INDEXES_SELECTED_VERSION_METADATA_ONLY","snapshot":SNAPSHOT,"arch":"amd64",
            "members_in_order":members,"projected_package_names_present":sorted(available),
            "projected_package_names_missing":sorted(WANTED-available),
            "separate_arch_all_closure":"NOT_ASSESSED",
            "seed_desired_not_solved":SEED+":amd64",
            "apt_transaction":"NOT_RUN","native_build":"NOT_RUN","installed_status":"NOT_ACCESSED",
            "essential_protected_host":"NOT_ASSESSED","security_policy":"NO_SYSTEM_MUTATION"}
    need(len(json.dumps(result,sort_keys=True,separators=(",",":")).encode())<=MAX_RECEIPT,"RECEIPT_LIMIT")
    return result
