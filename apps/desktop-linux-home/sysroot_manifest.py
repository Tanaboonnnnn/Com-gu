"""Pure admission for the future private Linux Home sysroot acquisition.

Call only with data bound by a trusted CI caller to one authenticated, frozen
stock APT list set. Hash equality here cannot prove who authenticated the lists.
Supply the final APT package choices, proof rows from their exact authenticated
Packages indices (retain duplicates), and all Print-URIs rows from the paired
stock confirmation. Input strings themselves grant no authority.
The result is an expected-data manifest for a later unprivileged archive verifier.
"""

from dataclasses import dataclass
import re


_HOST = {
    "noble": "archive.ubuntu.com",
    "noble-updates": "archive.ubuntu.com",
    "noble-security": "security.ubuntu.com",
}
_REQUIRED = frozenset({
    "libwebkit2gtk-4.1-dev", "libjavascriptcoregtk-4.1-dev", "libgtk-3-dev",
    "libcairo2-dev", "libglib2.0-dev", "libsoup-3.0-dev",
})
_COUNT_CAP = 256
# Exact selected count observed on the reviewed, empty Noble base proof.
NOBLE_BASE_PROBE_MAX_RECORDS = 425
PRINT_URI_ROW_MAX_CHARS = 1024
_ARCHIVE_CAP = 128 * 1024 * 1024
_TOTAL_CAP = 512 * 1024 * 1024
_NAME = re.compile(r"[a-z0-9][a-z0-9+.-]{1,63}")
_VERSION = re.compile(r"(?:[1-9][0-9]{0,9}:)?([0-9][0-9A-Za-z.+~-]{0,116})")
_SHA256 = re.compile(r"[0-9a-f]{64}")
_PRINT_URI = re.compile(
    r"'(https://[a-z0-9](?:[a-z0-9A-Z.:/_-]|%2b|%7e){0,511})' "
    r"([a-z0-9][a-z0-9A-Z.+%~_-]{0,255}) ([1-9][0-9]{0,8}) "
    r"(?:MD5Sum:[0-9a-f]{32}|SHA256:[0-9a-f]{64}|SHA512:[0-9a-f]{128})"
)


class Refused(ValueError):
    """Fixed diagnostic code only; never log an untrusted row."""


@dataclass(frozen=True, slots=True)
class Choice:
    name: str
    version: str
    architecture: str
    suite: str
    component: str


@dataclass(frozen=True, slots=True)
class SignedRecord:
    choice: Choice
    origin: str
    source: str
    filename: str
    size: int
    sha256: str


@dataclass(frozen=True, slots=True)
class Archive:
    choice: Choice
    uri: str
    cache_name: str
    size: int
    sha256: str


@dataclass(frozen=True, slots=True)
class Manifest:
    lists_sha256: str
    archives: tuple[Archive, ...]


def _require(ok, code):
    if not ok:
        raise Refused(code)


def _matches(pattern, value, cap):
    return type(value) is str and len(value) <= cap and pattern.fullmatch(value) is not None


def _version(choice):
    _require(type(choice) is Choice and _matches(_NAME, choice.name, 64) and
             _matches(_VERSION, choice.version, 128) and
             type(choice.architecture) is str and choice.architecture in ("amd64", "all") and
             type(choice.suite) is str and len(choice.suite) <= 14 and choice.suite in _HOST and
             type(choice.component) is str and choice.component in ("main", "universe"),
             "PACKAGE_CHOICE")
    return choice.version.rsplit(":", 1)[-1]


def reconcile(*, authenticated_lists_sha256, resolved_lists_sha256, records_lists_sha256,
              choices, signed_records, print_uri_rows, noble_base_probe=False):
    """Bind exact solver choices and locators to independent authenticated data.

    CI must prove frozen authenticated lists around each stage, use a pristine
    private archive cache, and bind each selection to its actual signed package
    index independently of the URI display. Capture the complete choice and URI
    sets (including any duplicates). The named base-only probe may accept more
    records, but not alternate suites or larger bytes. No package authority is granted.
    """
    seals = (authenticated_lists_sha256, resolved_lists_sha256, records_lists_sha256)
    _require(all(_matches(_SHA256, seal, 64) for seal in seals) and len(set(seals)) == 1,
             "LIST_SET_IDENTITY")
    _require(type(noble_base_probe) is bool, "MANIFEST_MODE")
    count_cap = NOBLE_BASE_PROBE_MAX_RECORDS if noble_base_probe else _COUNT_CAP
    _require(all(type(rows) is tuple and 0 < len(rows) <= count_cap
                 for rows in (choices, signed_records, print_uri_rows)), "MANIFEST_COUNT")

    versions = {}
    names = set()
    for choice in choices:
        version = _version(choice)
        _require(not noble_base_probe or choice.suite == "noble", "MANIFEST_PROBE_SUITE")
        _require(choice.name not in names, "DUPLICATE_CHOICE")
        names.add(choice.name)
        versions[choice] = version
    _require(_REQUIRED <= names, "REQUIRED_BUILD_SEEDS")

    by_uri = {}
    by_choice = set()
    total = 0
    for signed in signed_records:
        _require(type(signed) is SignedRecord, "SIGNED_RECORD")
        choice = signed.choice
        _version(choice)
        _require(choice in versions and choice not in by_choice, "SIGNED_RECORD_IDENTITY")
        _require(_matches(_NAME, signed.source, 64) and type(signed.origin) is str and
                 signed.origin == "Ubuntu", "SIGNED_ORIGIN")
        _require(type(signed.size) is int and 0 < signed.size <= _ARCHIVE_CAP and
                 _matches(_SHA256, signed.sha256, 64), "SIGNED_BYTES")
        bucket = signed.source[:4] if signed.source.startswith("lib") else signed.source[0]
        filename = (f"pool/{choice.component}/{bucket}/{signed.source}/"
                    f"{choice.name}_{versions[choice]}_{choice.architecture}.deb")
        _require(type(signed.filename) is str and signed.filename == filename, "SIGNED_PATH")
        # The stored Filename is literal. Stock APT URIEncode adds exactly
        # these escapes among our allowed pool-path characters.
        uri_path = filename.replace("+", "%2b").replace("~", "%7e")
        uri = f"https://{_HOST[choice.suite]}/ubuntu/{uri_path}"
        cache = f"{choice.name}_{choice.version.replace(':', '%3a')}_{choice.architecture}.deb"
        _require(uri not in by_uri, "DUPLICATE_LOCATOR")
        by_uri[uri] = Archive(choice, uri, cache, signed.size, signed.sha256)
        by_choice.add(choice)
        total += signed.size
        _require(total <= _TOTAL_CAP, "ARCHIVE_TOTAL_CAP")
    _require(by_choice == versions.keys(), "SIGNED_RECORD_COVERAGE")

    matched = set()
    for row in print_uri_rows:
        _require(type(row) is str and len(row) <= PRINT_URI_ROW_MAX_CHARS, "URI_ROW")
        match = _PRINT_URI.fullmatch(row)
        _require(match is not None, "URI_ROW")
        uri, cache, size = match.groups()
        _require(uri in by_uri and uri not in matched, "LOCATOR_IDENTITY")
        entry = by_uri[uri]
        _require(entry.cache_name == cache and entry.size == int(size), "LOCATOR_FIELDS")
        # The APT display checksum algorithm/value never selects bytes.
        matched.add(uri)
    _require(matched == by_uri.keys(), "LOCATOR_COVERAGE")

    return Manifest(authenticated_lists_sha256,
                    tuple(sorted(by_uri.values(), key=lambda item: item.choice.name)))
