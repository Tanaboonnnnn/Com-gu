"""Inert fixtures only; no APT, files, archive, network, or process actions."""
from dataclasses import replace
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).parent.parent))
from sysroot_manifest import Choice, NOBLE_BASE_PROBE_MAX_RECORDS, Refused, SignedRecord, reconcile


LIST = "1" * 64
SIGNED_SHA = "a" * 64
DISPLAY_MD5 = "b" * 32


def inputs():
    names = (
        ("libwebkit2gtk-4.1-dev", "webkit2gtk", "1:2.52.0-1ubuntu1.1", "amd64", "noble-security", "main"),
        ("libjavascriptcoregtk-4.1-dev", "webkit2gtk", "1:2.52.0-1ubuntu1.1", "amd64", "noble-security", "main"),
        ("libgtk-3-dev", "gtk+3.0", "3.24.41-4ubuntu1", "amd64", "noble", "main"),
        ("libcairo2-dev", "cairo", "1.18.0-3ubuntu2", "amd64", "noble", "main"),
        ("libglib2.0-dev", "glib2.0", "2.80.0-6ubuntu3.9", "amd64", "noble-updates", "main"),
        ("libsoup-3.0-dev", "libsoup3", "3.4.4-5ubuntu0.8", "amd64", "noble-updates", "main"),
        ("review-sdk-data", "review-sdk", "1.2+data~rc1", "all", "noble", "universe"),
    )
    choices, records, rows = [], [], []
    for i, (name, source, version, arch, suite, component) in enumerate(names):
        choice = Choice(name, version, arch, suite, component)
        bucket = source[:4] if source.startswith("lib") else source[0]
        pool = f"pool/{component}/{bucket}/{source}/{name}_{version.rsplit(':', 1)[-1]}_{arch}.deb"
        size = 4096 + i
        host = "security.ubuntu.com" if suite == "noble-security" else "archive.ubuntu.com"
        cache = f"{name}_{version.replace(':', '%3a')}_{arch}.deb"
        choices.append(choice)
        records.append(SignedRecord(choice, "Ubuntu", source, pool, size, SIGNED_SHA))
        uri_pool = pool.replace("+", "%2b").replace("~", "%7e")
        rows.append(f"'https://{host}/ubuntu/{uri_pool}' {cache} {size} MD5Sum:{DISPLAY_MD5}")
    return dict(authenticated_lists_sha256=LIST, resolved_lists_sha256=LIST,
                records_lists_sha256=LIST, choices=tuple(choices),
                signed_records=tuple(records), print_uri_rows=tuple(rows))


def base_probe_inputs(count):
    provided = inputs()
    choices = [replace(choice, suite="noble") for choice in provided["choices"][:6]]
    records = [replace(record, choice=choice)
               for choice, record in zip(choices, provided["signed_records"][:6], strict=True)]
    rows = [row.replace("https://security.ubuntu.com/", "https://archive.ubuntu.com/", 1)
            for row in provided["print_uri_rows"][:6]]
    for number in range(count - len(choices)):
        name = f"fixture-base-{number:04d}"
        choice = Choice(name, "1.0", "all", "noble", "universe")
        filename = f"pool/universe/f/{name}/{name}_1.0_all.deb"
        choices.append(choice)
        records.append(SignedRecord(choice, "Ubuntu", name, filename, 2048, SIGNED_SHA))
        rows.append(f"'https://archive.ubuntu.com/ubuntu/{filename}' {name}_1.0_all.deb 2048 MD5Sum:{DISPLAY_MD5}")
    return provided | {"choices": tuple(choices), "signed_records": tuple(records), "print_uri_rows": tuple(rows)}


class ManifestTests(unittest.TestCase):
    def test_epoch_mixed_arch_and_both_official_origins(self):
        provided = inputs()
        result = reconcile(**provided)
        self.assertEqual(result.lists_sha256, LIST)
        self.assertEqual(len(result.archives), 7)
        entries = {entry.choice.name: entry for entry in result.archives}
        webkit = entries["libwebkit2gtk-4.1-dev"]
        self.assertEqual(webkit.uri, "https://security.ubuntu.com/ubuntu/pool/main/w/webkit2gtk/"
                                    "libwebkit2gtk-4.1-dev_2.52.0-1ubuntu1.1_amd64.deb")
        self.assertEqual(webkit.cache_name, "libwebkit2gtk-4.1-dev_1%3a2.52.0-1ubuntu1.1_amd64.deb")
        self.assertEqual((webkit.size, webkit.sha256), (4096, SIGNED_SHA))
        self.assertEqual(entries["libgtk-3-dev"].uri, "https://archive.ubuntu.com/ubuntu/pool/main/g/"
                                                    "gtk%2b3.0/libgtk-3-dev_3.24.41-4ubuntu1_amd64.deb")
        all_entry = entries["review-sdk-data"]
        self.assertEqual(all_entry.choice.architecture, "all")
        self.assertEqual(all_entry.uri, "https://archive.ubuntu.com/ubuntu/pool/universe/r/"
                                       "review-sdk/review-sdk-data_1.2%2bdata%7erc1_all.deb")
        self.assertEqual(all_entry.cache_name, "review-sdk-data_1.2+data~rc1_all.deb")

    def test_printed_md5_does_not_choose_archive_digest(self):
        provided = inputs()
        baseline = reconcile(**provided)
        provided["print_uri_rows"] = tuple(
            row.replace(DISPLAY_MD5, "d" * 32) for row in provided["print_uri_rows"])
        self.assertEqual(reconcile(**provided), baseline)

    def test_list_identity_and_required_seed(self):
        for key in ("resolved_lists_sha256", "records_lists_sha256"):
            with self.subTest(key=key), self.assertRaisesRegex(Refused, "^LIST_SET_IDENTITY$"):
                reconcile(**(inputs() | {key: "2" * 64}))
        provided = inputs()
        with self.assertRaisesRegex(Refused, "^REQUIRED_BUILD_SEEDS$"):
            reconcile(**(provided | {"choices": provided["choices"][1:]}))

    def test_signed_identity_origin_and_byte_fields(self):
        provided = inputs()
        record, *tail = provided["signed_records"]
        variants = (
            (replace(record, origin="not-Ubuntu"), "SIGNED_ORIGIN"),
            (replace(record, sha256=DISPLAY_MD5), "SIGNED_BYTES"),
            (replace(record, size=True), "SIGNED_BYTES"),
            (replace(record, filename="../" + record.filename), "SIGNED_PATH"),
            (replace(record, filename=record.filename.replace("2.52.0", "2.53.0")), "SIGNED_PATH"),
            (replace(record, choice=replace(record.choice, suite="noble-updates")), "SIGNED_RECORD_IDENTITY"),
            (replace(record, choice=replace(record.choice, version="2.52.0-1ubuntu1.1")), "SIGNED_RECORD_IDENTITY"),
            (replace(record, choice=replace(record.choice, architecture="all")), "SIGNED_RECORD_IDENTITY"),
        )
        for bad, code in variants:
            with self.subTest(code=code), self.assertRaisesRegex(Refused, "^" + code + "$"):
                reconcile(**(provided | {"signed_records": (bad, *tail)}))

    def test_duplicates_and_incomplete_receipts_are_refused(self):
        provided = inputs()
        for key, code in (("choices", "DUPLICATE_CHOICE"), ("signed_records", "SIGNED_RECORD_IDENTITY"),
                          ("print_uri_rows", "LOCATOR_IDENTITY")):
            rows = provided[key]
            with self.subTest(key=key), self.assertRaisesRegex(Refused, "^" + code + "$"):
                reconcile(**(provided | {key: rows + (rows[0],)}))
        choices = provided["choices"]
        with self.assertRaisesRegex(Refused, "^DUPLICATE_CHOICE$"):
            reconcile(**(provided | {"choices": choices + (replace(choices[0], architecture="all"),)}))
        for key, code in (("signed_records", "SIGNED_RECORD_COVERAGE"), ("print_uri_rows", "LOCATOR_COVERAGE")):
            with self.subTest(key=key), self.assertRaisesRegex(Refused, "^" + code + "$"):
                reconcile(**(provided | {key: provided[key][1:]}))

    def test_locator_alias_unknown_wrapping_size_and_name_refused(self):
        provided = inputs()
        row, *tail = provided["print_uri_rows"]
        variants = (
            (row.replace("security.ubuntu.com", "archive.ubuntu.com"), "LOCATOR_IDENTITY"),
            (row.replace("security.ubuntu.com", "security.ubuntu.com:443"), "LOCATOR_IDENTITY"),
            (row.replace("/ubuntu/pool/", "/ubuntu//pool/"), "LOCATOR_IDENTITY"),
            (row.replace("/ubuntu/pool/", "/ubuntu/%2e/pool/"), "URI_ROW"),
            (row.replace("security.ubuntu.com", "wrong.example"), "LOCATOR_IDENTITY"),
            (row.replace(" 4096 ", " 4097 "), "LOCATOR_FIELDS"),
            (row.replace("1%3a", "1%3A"), "LOCATOR_FIELDS"),
            ("APT " + row, "URI_ROW"),
            (row + " ", "URI_ROW"),
            ("x" * 1025, "URI_ROW"),
        )
        for bad, code in variants:
            with self.subTest(code=code), self.assertRaisesRegex(Refused, "^" + code + "$"):
                reconcile(**(provided | {"print_uri_rows": (bad, *tail)}))

    def test_signed_literal_path_is_not_replaced_with_uri_spelling_or_aliases(self):
        provided = inputs()
        records = provided["signed_records"]
        gtk = records[2]
        self.assertIn("/gtk+3.0/", gtk.filename)
        wrong_signed = replace(gtk, filename=gtk.filename.replace("+", "%2b"))
        with self.assertRaisesRegex(Refused, "^SIGNED_PATH$"):
            reconcile(**(provided | {"signed_records": records[:2] + (wrong_signed,) + records[3:]}))
        rows = provided["print_uri_rows"]
        for alternate in ("%2B", "+", "%2f", "%2e", "%20", "%00", "%252b"):
            row = rows[2].replace("%2b", alternate)
            with self.subTest(alternate=alternate), self.assertRaisesRegex(Refused, "^URI_ROW$"):
                reconcile(**(provided | {"print_uri_rows": rows[:2] + (row,) + rows[3:]}))
        row = rows[-1].replace("%7e", "~", 1)
        with self.assertRaisesRegex(Refused, "^URI_ROW$"):
            reconcile(**(provided | {"print_uri_rows": rows[:-1] + (row,)}))

    def test_exact_observed_count_is_admitted_only_in_base_probe(self):
        cap = NOBLE_BASE_PROBE_MAX_RECORDS
        self.assertEqual(cap, 425)
        provided = base_probe_inputs(cap)
        result = reconcile(**provided, noble_base_probe=True)
        self.assertEqual(len(result.archives), cap)
        self.assertEqual(len({entry.uri for entry in result.archives}), cap)
        self.assertEqual(sum(entry.size for entry in result.archives),
                         6 * 4096 + sum(range(6)) + (cap - 6) * 2048)
        with self.assertRaisesRegex(Refused, "^MANIFEST_COUNT$"):
            reconcile(**base_probe_inputs(cap + 1), noble_base_probe=True)
        with self.assertRaisesRegex(Refused, "^MANIFEST_COUNT$"):
            reconcile(**provided)
        with self.assertRaisesRegex(Refused, "^MANIFEST_PROBE_SUITE$"):
            reconcile(**inputs(), noble_base_probe=True)
        with self.assertRaisesRegex(Refused, "^MANIFEST_MODE$"):
            reconcile(**inputs(), noble_base_probe=1)
        with self.assertRaisesRegex(Refused, "^URI_ROW$"):
            reconcile(**(provided | {"print_uri_rows": provided["print_uri_rows"][:-1] + ("a" * 1025,)}),
                      noble_base_probe=True)

    def test_caps_hold_without_real_package_data(self):
        provided = inputs()
        with self.assertRaisesRegex(Refused, "^MANIFEST_COUNT$"):
            reconcile(**(provided | {"print_uri_rows": (provided["print_uri_rows"][0],) * 257}))
        large = tuple(replace(record, size=100 * 1024 * 1024) for record in provided["signed_records"])
        with self.assertRaisesRegex(Refused, "^ARCHIVE_TOTAL_CAP$"):
            reconcile(**(provided | {"signed_records": large}))


if __name__ == "__main__":
    unittest.main()
