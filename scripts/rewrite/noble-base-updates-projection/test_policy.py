"""Benign offline fixtures only: synthetic verifier result, no real signatures."""
import dataclasses
import datetime as dt
import pathlib
import runpy
import unittest

m=runpy.run_path(str(pathlib.Path(__file__).with_name("policy.py")))
Pocket = m["Pocket"]
Reject = m["Rejected"]
project = m["project"]
UTC = m["UTC"]
W = m["WANTED"]
RAW = b"synthetic envelope only, NOT signed or fetched"
F = m["TrustedVerifierResult"]
HASH = m["digest"]
TYPE = m["KEY"]
FIXTURE_SIGNED_AT = dt.datetime(2026, 12, 20, 18, 0, tzinfo=UTC)


def fixture(pocket, *, date=None, expires=None, arch="amd64 arm64", suffix="", newline="\n"):
    when=date or ("Thu, 25 Apr 2024 15:10:33 UTC" if pocket is Pocket.BASE else "Sun, 20 Dec 2026 17:58:00 UTC")
    pairs=m["BASE_CORROBORATION"] if pocket is Pocket.BASE else {W[0]:(123,"1"*64),W[1]:(456,"2"*64)}
    lines=["Origin: Ubuntu","Label: Ubuntu",f"Suite: {pocket.value}","Version: 24.04","Codename: noble",
           f"Date: {when}",f"Architectures: {arch}","Components: main restricted universe multiverse"]
    if expires:
        lines += [f"Valid-Until: {expires}"]
    lines += ["SHA256:", *(f" {checksum}\t{size} {name}" for name,(size,checksum) in pairs.items())]
    return (newline.join(lines)+suffix).encode()


def evidence(clear, at=FIXTURE_SIGNED_AT):
    return F(TYPE,1,at,"3"*64,HASH(RAW),HASH(clear))


class TestPolicy(unittest.TestCase):
    def check(self,p,b,ev=None):
        return project(p,RAW,b,ev or evidence(b))

    def test_fixed_order_and_no_security(self):
        self.assertEqual(m["FIXED_ORDINAL"],(Pocket.BASE,Pocket.UPDATES))
        self.assertEqual(len(m["FIXED_URL"]),2)
        with self.assertRaisesRegex(Reject,"UNKNOWN_POCKET"):
            self.check("noble-security",fixture(Pocket.BASE))

    def test_base_date_is_2024_and_can_have_2024_signature(self):
        b=fixture(Pocket.BASE)
        ev=evidence(b,dt.datetime(2024,4,25,15,11,tzinfo=UTC))
        v=self.check(Pocket.BASE,b,ev)
        self.assertEqual(v["published"],"2024-04-25T15:10:33+00:00")
        self.assertEqual(set(v["two_advertised_indexes_not_fetched"]),set(W))

    def test_base_date_and_digest_fail(self):
        with self.assertRaisesRegex(Reject,"BASE_RELEASE_DATE"):
            self.check(Pocket.BASE,fixture(Pocket.BASE,date="Sun, 20 Dec 2026 17:59:00 UTC"))
        b=fixture(Pocket.BASE).replace(b"1401160",b"1401161")
        with self.assertRaisesRegex(Reject,"BASE_REFERENCES_DIFFER"):
            self.check(Pocket.BASE,b)

    def test_rolling_boundary_is_fixed_but_not_security_48h(self):
        b=fixture(Pocket.UPDATES,date="Mon, 14 Dec 2026 00:00:00 UTC")
        good=self.check(Pocket.UPDATES,b)
        self.assertEqual(good["historical_validity"],"VALID_UNTIL_NOT_PUBLISHED")
        with self.assertRaisesRegex(Reject,"UPDATES_HISTORICAL_FLOOR"):
            self.check(Pocket.UPDATES,fixture(Pocket.UPDATES,date="Sun, 13 Dec 2026 23:59:59 UTC"))

    def test_time_and_expiry(self):
        b=fixture(Pocket.UPDATES)
        with self.assertRaisesRegex(Reject,"HISTORICAL_TIME"):
            self.check(Pocket.UPDATES,b,evidence(b,dt.datetime(2026,12,21,0,0,1,tzinfo=UTC)))
        with self.assertRaisesRegex(Reject,"HISTORICAL_TIME"):
            self.check(Pocket.UPDATES,b,evidence(b,dt.datetime(2026,12,20,17,57,59,tzinfo=UTC)))
        expired=fixture(Pocket.UPDATES,expires="Sun, 20 Dec 2026 23:59:59 UTC")
        with self.assertRaisesRegex(Reject,"NOT_VALID_AT_CUTOFF"):
            self.check(Pocket.UPDATES,expired)
        valid=fixture(Pocket.UPDATES,expires="Mon, 21 Dec 2026 00:00:00 UTC")
        self.assertEqual(self.check(Pocket.UPDATES,valid)["historical_validity"],"SIGNED_CUTOFF_CHECKED")

    def test_suite_arch_verifier(self):
        b=fixture(Pocket.UPDATES)
        with self.assertRaisesRegex(Reject,"RELEASE_IDENTITY"):
            self.check(Pocket.BASE,b)
        with self.assertRaisesRegex(Reject,"INDEX_SCOPE"):
            self.check(Pocket.UPDATES,fixture(Pocket.UPDATES,arch="arm64"))
        for fields in ({"signature_count":2},{"signer_fingerprint":"F"*40},{"signature_count":True}):
            with self.assertRaisesRegex(Reject,"VERIFIER_IDENTITY"):
                self.check(Pocket.UPDATES,b,dataclasses.replace(evidence(b),**fields))
        with self.assertRaisesRegex(Reject,"VERIFIER_BYTES"):
            self.check(Pocket.UPDATES,b,dataclasses.replace(evidence(b),clear_sha256="a"*64))

    def test_opaque_and_archall_only_signal(self):
        b=fixture(Pocket.UPDATES,arch="amd64 all",suffix="\n inert fixture unknown @ row, no path parsing")
        r=self.check(Pocket.UPDATES,b)
        self.assertEqual(r["opaque_sha256_rows"],1)
        self.assertEqual(r["arch_all"],"SEPARATE_ARCH_ALL_REVIEW_REQUIRED")
        self.assertNotIn("inert fixture",str(r))
        self.assertEqual(r["full_apt_metadata_validation"],"NOT_RUN")
        self.assertFalse(r["immutable_snapshot_pin"])

    def test_only_exact_target_rows(self):
        base=fixture(Pocket.UPDATES)
        for row in (f" {'1'*64} 123 {W[0]}",f" {'1'*64} 123 /{W[0]}",
                    f" {'1'*64} 123 {W[0]}.append",f" malformed {W[0]}"):
            with self.assertRaisesRegex(Reject,"WANTED_ROW"):
                self.check(Pocket.UPDATES,base+b"\n"+row.encode())
        with self.assertRaisesRegex(Reject,"MISSING_WANTED_ROW"):
            self.check(Pocket.UPDATES,base.replace(W[1].encode(),b"unrelated.bin"))

    def test_framing(self):
        b=fixture(Pocket.UPDATES)
        reference=self.check(Pocket.UPDATES,b)
        self.assertEqual(reference.pop("clear_sha256"),HASH(b))
        for encoding in (b+b"\n",b.replace(b"\n",b"\r\n"),b.replace(b"\n",b"\r\n")+b"\r\n"):
            verdict=self.check(Pocket.UPDATES,encoding)
            self.assertEqual(verdict.pop("clear_sha256"),HASH(encoding))
            self.assertEqual(reference,verdict)
        with self.assertRaisesRegex(Reject,"BARE_CR"):
            self.check(Pocket.UPDATES,b+b"\r")
        with self.assertRaisesRegex(Reject,"RELEASE_STANZA_COUNT"):
            self.check(Pocket.UPDATES,b+b"\n\t\n Other fixture")
        with self.assertRaisesRegex(Reject,"ROW_LIMIT"):
            self.check(Pocket.UPDATES,b+b"\n opaque"*9998)
        with self.assertRaisesRegex(Reject,"LINE_LIMIT"):
            self.check(Pocket.UPDATES,b+b"\n "+b"x"*4096)
        with self.assertRaisesRegex(Reject,"BYTE_LIMIT"):
            self.check(Pocket.UPDATES,b+b"\n "+b"x"*(512*1024))


if __name__=="__main__":
    unittest.main()
