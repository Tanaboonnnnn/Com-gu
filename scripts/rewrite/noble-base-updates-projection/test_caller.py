"""Offline contract tests. Never start real GnuPG, HTTP, or caller main mode."""
import datetime as dt
import io
import json
import pathlib
import runpy
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
CALLER = runpy.run_path(str(HERE/"caller.py"))
G = CALLER["fetch"].__globals__
REJECT = G["Reject"]
SIGNER = G["SIGNER"]
RAW = (b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n"
       b"Synthetic cleartext; no actual signature\n-----BEGIN PGP SIGNATURE-----\n"
       b"inert offline bytes\n-----END PGP SIGNATURE-----\n")
FIXTURE_KEY = b"synthetic fixture, no key"
SIGN_TIME = dt.datetime(2026,12,20,19,0,tzinfo=dt.timezone.utc)


def status(*, fpr=SIGNER, at=SIGN_TIME, expiration="0", algo="1", digest="8", sigclass="01"):
    epoch = int(at.timestamp())
    return (f"[GNUPG:] NEWSIG\n[GNUPG:] KEY_CONSIDERED {SIGNER} 0\n"
            f"[GNUPG:] GOODSIG {SIGNER[-16:]} Synthetic Archive\n"
            f"[GNUPG:] VALIDSIG {fpr} {at.date().isoformat()} {epoch} {expiration} 4 0 "
            f"{algo} {digest} {sigclass} {SIGNER}\n").encode()


class Response:
    def __init__(self, code, headers, data):
        self.status = code
        self.headers = headers
        self.data = io.BytesIO(data)

    def getheaders(self):
        return self.headers

    def read1(self,n):
        return self.data.read(n)

    def __enter__(self):
        return self

    def __exit__(self,*args):
        return None


class TestCaller(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.policy=G["load_verified_policy"]()

    def use_http(self, response, path=None):
        connection=mock.Mock()
        connection.getresponse.return_value=response
        with mock.patch.object(G["ssl"],"SSLContext") as tls, \
             mock.patch.object(G["http"].client,"HTTPSConnection",return_value=connection) as factory:
            chosen=path or G["PATHS"][0]
            out=G["fetch"](chosen)
            factory.assert_called_once_with(G["HOST"],443,context=tls.return_value,timeout=6)
            connection.request.assert_called_once_with("GET",chosen,headers={"Accept-Encoding":"identity","Connection":"close"})
            connection.close.assert_called_once()
            tls.return_value.load_verify_locations.assert_called_once_with(cafile=G["CA"])
        return out

    def test_http_only_literal_endpoints(self):
        self.assertEqual(self.use_http(Response(200,[("Content-Length","3")],b"yes")),b"yes")
        self.assertEqual(self.use_http(Response(200,[("Transfer-Encoding","chunked")],b"yes"),G["PATHS"][1]),b"yes")
        with mock.patch.object(G["http"].client,"HTTPSConnection") as net:
            for wrong in ("/ubuntu/20261221T000000Z/dists/noble-security/InRelease",G["PATHS"][0]+"?retry"):
                with self.assertRaisesRegex(REJECT,"UNAPPROVED_PATH"):
                    G["fetch"](wrong)
            net.assert_not_called()

    def test_framing_rejects_redirect_duplicates_truncation_and_overflow(self):
        for code,h,body,why in [
            (302,[("Location","https://example.invalid/")],b"","NON_200"),
            (200,[("Content-Length","3"),("content-length","3")],b"yes","DUPLICATE"),
            (200,[("Content-Length","3"),("Transfer-Encoding","chunked")],b"yes","HTTP_FRAMING"),
            (200,[("Content-Encoding","gzip")],b"yes","HTTP_COMPRESSION"),
            (200,[("Content-Length","4")],b"yes","HTTP_TRUNCATED"),
            (200,[("Content-Length","524289")],b"yes","HTTP_LENGTH"),
            (200,[],b"x"*(G["MAX"]+1),"HTTP_BYTE_CAP")]:
            with self.subTest(why=why):
                with self.assertRaisesRegex(REJECT,why):
                    self.use_http(Response(code,h,body))

    def test_status_does_not_reuse_security_48h_and_rejects_negative_status(self):
        cutoff=self.policy.CUTOFF
        early=dt.datetime(2024,4,25,15,11,tzinfo=dt.timezone.utc)
        self.assertEqual(G["parse_status"](status(at=early),cutoff),early)
        self.assertEqual(G["parse_status"](status(),cutoff),SIGN_TIME)
        for case in (status()+b"[GNUPG:] REVKEYSIG x\n",status()+b"[GNUPG:] EXPKEYSIG x\n",
                     status()+b"[GNUPG:] ERRSIG x\n",status()+b"[GNUPG:] NO_PUBKEY x\n",
                     status()+b"[GNUPG:] UNKNOWN x\n",status()+status(),
                     status().replace(b"GOODSIG",b"PLAINTEXT"),status(fpr="A"*40),
                     status(algo="17"),status(digest="2"),status(sigclass="00"),status(expiration="1")):
            with self.assertRaises(REJECT):
                G["parse_status"](case,cutoff)

    def test_cleartext_single_armor_requires_no_appended_content(self):
        G["require_clear_signed_frame"](RAW)
        G["require_clear_signed_frame"](RAW.replace(b"\n",b"\r\n"))
        for bad in (b"unsigned",RAW+RAW,RAW+b"opaque unsigned ending",b"prefix\n"+RAW):
            with self.assertRaisesRegex(REJECT,"CLEAR_SIGNATURE_FRAME"):
                G["require_clear_signed_frame"](bad)

    def test_verified_receipt_from_fake_process_files_and_status_only(self):
        payload=b"synthetic clear bytes"
        def fake(args,**kw):
            self.assertEqual(args[0],"/usr/bin/gpgv")
            self.assertEqual(kw["timeout"],8)
            self.assertEqual(set(kw["env"]),{"PATH","LC_ALL","HOME","TMPDIR"})
            self.assertTrue(kw["close_fds"])
            pathlib.Path(args[args.index("--output")+1]).write_bytes(payload)
            kw["stdout"].write(status())
            return subprocess.CompletedProcess(args,0)
        with tempfile.TemporaryDirectory() as d, \
             mock.patch.dict(G,{"KEYRING_SHA":G["sha"](FIXTURE_KEY)}), \
             mock.patch.object(G["subprocess"],"run",side_effect=fake) as process:
            clear,ev=G["verified_bytes"](self.policy,pathlib.Path(d),RAW,FIXTURE_KEY)
            process.assert_called_once()
            self.assertEqual(clear,payload)
            self.assertEqual((ev.signer_fingerprint,ev.signature_count,ev.signed_at),(SIGNER,1,SIGN_TIME))
            self.assertEqual((ev.raw_sha256,ev.clear_sha256),(G["sha"](RAW),G["sha"](payload)))

    def test_bad_verifier_exit_no_receipt(self):
        with tempfile.TemporaryDirectory() as d, \
             mock.patch.dict(G,{"KEYRING_SHA":G["sha"](FIXTURE_KEY)}), \
             mock.patch.object(G["subprocess"],"run",return_value=subprocess.CompletedProcess([],2)):
            with self.assertRaisesRegex(REJECT,"GPGV_REJECTED"):
                G["verified_bytes"](self.policy,pathlib.Path(d),RAW,FIXTURE_KEY)

    def test_modules_merge_only_after_two_ordered_accepted_envelopes(self):
        class MockPolicy:
            FIXED_ORDINAL=self.policy.FIXED_ORDINAL
            Rejected=self.policy.Rejected
            def project(self,pocket,raw,clear,actual):
                if actual!=b"synthetic-process-result":
                    raise AssertionError("verifier result not propagated")
                return {"suite":pocket.value}
        with tempfile.TemporaryDirectory() as d, \
             mock.patch.dict(G,{"fetch":mock.Mock(return_value=RAW),
                               "verified_bytes":mock.Mock(return_value=(RAW,b"synthetic-process-result"))}):
            got=G["run_pair"](MockPolicy(),pathlib.Path(d),FIXTURE_KEY)
            self.assertEqual(got,[{"suite":"noble"},{"suite":"noble-updates"}])
            self.assertEqual([x.args[0] for x in G["fetch"].call_args_list],list(G["PATHS"]))
        for failed_stage in ("https","signature","projection"):
            calls=mock.Mock(return_value=RAW)
            verify=mock.Mock(return_value=(RAW,b"synthetic-process-result"))
            pol=MockPolicy()
            if failed_stage=="https":
                calls.side_effect=REJECT("HTTP_FIXTURE")
            elif failed_stage=="signature":
                verify.side_effect=REJECT("GPG_FIXTURE")
            else:
                pol.project=mock.Mock(side_effect=REJECT("PROJECTION_FIXTURE"))
            with tempfile.TemporaryDirectory() as d,mock.patch.dict(G,{"fetch":calls,"verified_bytes":verify}):
                with self.assertRaisesRegex(REJECT,"noble::"+failed_stage):
                    G["run_pair"](pol,pathlib.Path(d),FIXTURE_KEY)
                calls.assert_called_once_with(G["PATHS"][0])

    def test_guards_before_sensitive_calls(self):
        wrapper=HERE/"caller_wrapper.sh"
        subprocess.run(["/bin/bash","-n",str(wrapper)],check=True)
        x=subprocess.run(["/bin/bash",str(wrapper),"--fixture-wrong-mode"],text=True,
                         capture_output=True,env={"PATH":"/usr/bin:/bin","LC_ALL":"C"},timeout=3)
        self.assertEqual(x.returncode,1)
        self.assertEqual(x.stderr.strip(),"NO_ENVELOPE_PAIR::wrapper::UNREVIEWED_JOB")
        self.assertFalse(x.stdout)
        # Exact local clear/frame I/O bounds; never consult existing system files.
        with tempfile.TemporaryDirectory() as d:
            a=pathlib.Path(d)/"fixture"
            a.write_bytes(b"123")
            l=pathlib.Path(d)/"alias"
            l.symlink_to(a)
            self.assertEqual(G["read_regular"](a,3),b"123")
            with self.assertRaises(OSError):
                G["read_regular"](l,3)
            with self.assertRaisesRegex(REJECT,"FILE_LIMIT"):
                G["read_regular"](a,2)


if __name__=="__main__":
    unittest.main()
