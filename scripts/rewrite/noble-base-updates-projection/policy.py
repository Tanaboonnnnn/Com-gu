"""Offline policy/projection only; does not fetch or verify OpenPGP itself."""
import datetime as dt
import hashlib
import re
from dataclasses import dataclass
from enum import Enum
from types import MappingProxyType

UTC = dt.timezone.utc
SNAPSHOT = "20261221T000000Z"
CUTOFF = dt.datetime(2026, 12, 21, tzinfo=UTC)
BASE_DATE = dt.datetime(2024, 4, 25, 15, 10, 33, tzinfo=UTC)
# Conservative project threshold for the rolling pocket, not an observed date
# or an Ubuntu publication/freshness guarantee.
UPDATES_NOT_BEFORE = dt.datetime(2026, 12, 14, tzinfo=UTC)
KEY = "F6ECB3762474EDA9D21B7022871920D1991BC93C"
BYTE_LIMIT = 512 * 1024
ROW_LIMIT = 9999
LINE_LIMIT = 4096
WANTED = ("main/binary-amd64/Packages.xz", "universe/binary-amd64/Packages.xz")
BASE_CORROBORATION = MappingProxyType({
    WANTED[0]: (1401160, "2a6a199e1031a5c279cb346646d594993f35b1c03dd4a82aaa0323980dd92451"),
    WANTED[1]: (15037908, "ba9057fa1b91438cc8a1d26808d00c85389fe101d0c1496254df97236405599a"),
})
HEX256 = re.compile(r"[0-9a-f]{64}")
MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()
DAYS = "Mon Tue Wed Thu Fri Sat Sun".split()


class Pocket(Enum):
    BASE = "noble"
    UPDATES = "noble-updates"


FIXED_ORDINAL = (Pocket.BASE, Pocket.UPDATES)
FIXED_URL = MappingProxyType({
    Pocket.BASE: "https://snapshot.ubuntu.com/ubuntu/20261221T000000Z/dists/noble/InRelease",
    Pocket.UPDATES: "https://snapshot.ubuntu.com/ubuntu/20261221T000000Z/dists/noble-updates/InRelease",
})


@dataclass(frozen=True)
class TrustedVerifierResult:
    """Only reviewed in-process OpenPGP verifier may supply this; not CLI input."""
    signer_fingerprint: str
    signature_count: int
    signed_at: dt.datetime
    keyring_sha256: str
    raw_sha256: str
    clear_sha256: str


class Rejected(ValueError):
    pass


def need(ok, label):
    if not ok:
        raise Rejected(label)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def date(text):
    m = re.fullmatch(
        r"([A-Z][a-z]{2}), ([0-9]{1,2}) ([A-Z][a-z]{2}) ([0-9]{4}) "
        r"([0-9]{2}):([0-9]{2}):([0-9]{2}) (UTC|GMT|\+0000)", text
    )
    need(m is not None, "DATE_FORMAT")
    weekday, day, mon, year, hour, minute, sec, _ = m.groups()
    need(mon in MONTHS, "DATE_MONTH")
    try:
        result = dt.datetime(int(year), MONTHS.index(mon)+1, int(day), int(hour), int(minute), int(sec), tzinfo=UTC)
    except ValueError:
        raise Rejected("DATE_VALUE") from None
    need(DAYS[result.weekday()] == weekday, "DATE_WEEKDAY")
    return result


def fields(clear):
    try:
        text = clear.decode("utf-8", "strict")
    except UnicodeError:
        raise Rejected("RELEASE_ENCODING") from None
    need(not any(ord(c) < 32 and c not in "\n\r\t" for c in text), "RELEASE_CONTROL")
    lines = text.split("\n")
    f = {}
    active = None
    closed = False
    for i, raw in enumerate(lines):
        line = raw.removesuffix("\r") if i+1 < len(lines) else raw
        need("\r" not in line, "BARE_CR")
        need(len(line) <= LINE_LIMIT, "LINE_LIMIT")
        if not line.strip(" \t"):
            closed = closed or bool(f)
            continue
        need(not closed, "RELEASE_STANZA_COUNT")
        if line.startswith((" ", "\t")):
            need(active in ("SHA256","Description","MD5Sum","SHA1","SHA512"), "CONTINUATION")
            need(len(f[active]) < ROW_LIMIT+1, "ROW_LIMIT")
            f[active].append(line)
            continue
        name, sep, value = line.partition(":")
        need(sep and re.fullmatch(r"[A-Za-z0-9-]{1,64}",name)
             and all(k.lower()!=name.lower() for k in f), "RELEASE_FIELD")
        need(len(f) < 64, "FIELD_LIMIT")
        active = name
        f[name] = [value.strip(" \t")]
    return f


def project(pocket, raw, clear, verified):
    """Authenticated, literal two-index projection; never follows an index path."""
    need(type(pocket) is Pocket, "UNKNOWN_POCKET")
    need(type(raw) is bytes and type(clear) is bytes and 0 < len(raw) <= BYTE_LIMIT
         and 0 < len(clear) <= BYTE_LIMIT, "BYTE_LIMIT")
    need(type(verified) is TrustedVerifierResult and type(verified.signature_count) is int and
         verified.signature_count == 1 and verified.signer_fingerprint == KEY and
         bool(HEX256.fullmatch(verified.keyring_sha256)), "VERIFIER_IDENTITY")
    need(digest(raw) == verified.raw_sha256 and digest(clear) == verified.clear_sha256, "VERIFIER_BYTES")
    need(type(verified.signed_at) is dt.datetime and verified.signed_at.tzinfo is UTC, "SIGNATURE_TIME_FORMAT")
    f = fields(clear)
    def one(name, default=None):
        if name not in f:
            return default
        need(len(f[name]) == 1 and bool(f[name][0]), "RELEASE_SINGLE_VALUE")
        return f[name][0]
    need(tuple(one(k) for k in ("Origin","Label","Suite","Codename","Version")) ==
         ("Ubuntu","Ubuntu",pocket.value,"noble","24.04"), "RELEASE_IDENTITY")
    published = date(one("Date",""))
    if pocket is Pocket.BASE:
        need(published == BASE_DATE, "BASE_RELEASE_DATE")
    else:
        need(UPDATES_NOT_BEFORE <= published, "UPDATES_HISTORICAL_FLOOR")
    need(published <= verified.signed_at <= CUTOFF, "HISTORICAL_TIME")
    until_raw = one("Valid-Until")
    until = date(until_raw) if until_raw is not None else None
    if until is not None:
        need(CUTOFF <= until, "NOT_VALID_AT_CUTOFF")
    components = one("Components","").split()
    arch = one("Architectures","").split()
    need("amd64" in arch and {"main","universe"} <= set(components), "INDEX_SCOPE")
    rows = f.get("SHA256",[])
    need(rows and rows[0] == "" and len(rows) <= ROW_LIMIT+1, "SHA256_SECTION")
    found = {}
    opaque = 0
    for line in rows[1:]:
        key = [n for n in WANTED if n in line]
        if not key:
            opaque += 1
            continue
        need(len(key) == 1, "WANTED_ROW")
        name = key[0]
        match = re.fullmatch(r"[ \t]+([0-9a-f]{64})[ \t]+([0-9]{1,13})[ \t]+"
                             + re.escape(name) + r"[ \t]*",line)
        need(match is not None and name not in found, "WANTED_ROW_OR_DUPLICATE")
        checksum, size = match.groups()
        need(0 < int(size) < 32*1024*1024, "INDEX_SIZE")
        found[name] = (int(size), checksum)
    need(set(found) == set(WANTED), "MISSING_WANTED_ROW")
    if pocket is Pocket.BASE:
        need(found == BASE_CORROBORATION, "BASE_REFERENCES_DIFFER")
    arch_all_flag = ("SEPARATE_ARCH_ALL_REVIEW_REQUIRED"
                    if "all" in arch and "Packages" not in one("No-Support-for-Architecture-all","").split()
                    else "SEPARATE_ARCH_ALL_NOT_ADVERTISED")
    return {"scope":"SIGNED_ENVELOPE_TWO_REFERENCES_ONLY", "snapshot_requested":SNAPSHOT,
            "suite":pocket.value,"arch":"amd64","url":FIXED_URL[pocket],"published":published.isoformat(),
            "checked_at_historical_cutoff":CUTOFF.isoformat(),"signed_at":verified.signed_at.isoformat(),
            "historical_validity":"SIGNED_CUTOFF_CHECKED" if until else "VALID_UNTIL_NOT_PUBLISHED",
            "valid_until":until.isoformat() if until else None,
            "raw_sha256":verified.raw_sha256,"raw_bytes":len(raw),"clear_sha256":verified.clear_sha256,
            "archive_signer":KEY,"keyring_sha256":verified.keyring_sha256,
            "two_advertised_indexes_not_fetched":{n:{"size":v[0],"sha256":v[1]} for n,v in found.items()},
            "opaque_sha256_rows":opaque, "arch_all":arch_all_flag,
            "native_dependency_closure":"NOT_RUN","full_apt_metadata_validation":"NOT_RUN",
            "immutable_snapshot_pin":False}
