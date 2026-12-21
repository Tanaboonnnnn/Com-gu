import hashlib
import io
import shutil
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from package_size import analyze_deb, summarize

ROOT = Path(__file__).resolve().parent


def archive(entries):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as ar:
        for name, data, kind in entries:
            member = tarfile.TarInfo(name)
            member.type = kind
            member.size = len(data)
            if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                member.linkname = "target.exe"
            ar.addfile(member, io.BytesIO(data))
    return buf.getvalue()


def deb(payload):
    # Portable ar archive containing a real Debian 2.0 data member; no scripts.
    def member(name, body):
        header = f"{name + '/':16}{'0':12}{'0':6}{'0':6}{'100644':8}{len(body):10}"
        return header.encode() + b'`\n' + body + (b'\n' if len(body) % 2 else b'')
    return b'!<arch>\n' + member('debian-binary', b'2.0\n') + member('control.tar', archive([])) + member('data.tar', payload)


class InventoryTests(unittest.TestCase):
    def test_skip_nonregular_and_count_bytes_not_links(self):
        raw = archive([("bin.exe", b"abc", tarfile.REGTYPE), ("d.exe", b"", tarfile.DIRTYPE),
                       ("sym.exe", b"", tarfile.SYMTYPE), ("hard.exe", b"", tarfile.LNKTYPE)])
        result = summarize(io.BytesIO(raw))
        self.assertEqual((1, 3, 3), (result["file_count"], result["file_bytes"], result["skipped_nonregular"]))
        self.assertEqual(1, result["foreign_os_candidates"]["file_count"])

    def test_disjoint_components_and_advisory_tags(self):
        prefix = "./opt/ComGu/resources/app.asar.unpacked/node_modules/"
        files = [(prefix+"@microsoft/mxc-sdk/bin/x64/a.DLL", 9), (prefix+"@microsoft/mxc-sdk/bin/x64/lxc-exec", 4),
                 ("./opt/ComGu/resources/tunnel/NOTICE", 3), ("./other/x64/a.exe.md", 5),
                 ("./opt/ComGu/resources/app.asar", 2), (prefix+"@microsoft/mxc-sdk-other/tag", 1)]
        r = summarize(io.BytesIO(archive([(p,b"x"*n,tarfile.REGTYPE) for p,n in files])))
        self.assertEqual({"file_count": 2, "bytes": 13}, r["components"]["mxc_sdk"])
        self.assertEqual(9, r["foreign_os_candidates"]["bytes"])
        self.assertEqual(24, sum(c["bytes"] for c in r["components"].values()))

    def test_top_30_stable_tiebreak(self):
        files = [(f"a{n:02}", b"x", tarfile.REGTYPE) for n in reversed(range(33))]
        files.append(("large",b"xx",tarfile.REGTYPE))
        top = summarize(io.BytesIO(archive(files)))["top_30_files"]
        self.assertEqual(["large"]+[f"a{n:02}" for n in range(29)], [row["path"] for row in top])

    def test_distinct_linux_libvips_notice_and_sharp_wrapper(self):
        base = "opt/ComGu/resources/"
        entries = [(base+"THIRD-PARTY-NOTICES-sharp-libvips-linux-x64.md", b"n", tarfile.REGTYPE),
                   (base+"app.asar.unpacked/node_modules/sharp/dist/libvips.mjs", b"wrapper", tarfile.REGTYPE),
                   ("other/helper.DYLIB", b"not parsed", tarfile.REGTYPE)]
        result = summarize(io.BytesIO(archive(entries)))
        self.assertEqual(1, result["components"]["libvips_and_notices"]["bytes"])
        self.assertEqual(7, result["components"]["sharp_excluding_libvips"]["bytes"])
        self.assertEqual(1, result["foreign_os_candidates"]["file_count"])

    def test_reject_ambiguous_names_instead_of_double_counting(self):
        for names in [("a", "./a"), ("a", "../b"), ("a", "/b")]:
            with self.subTest(names=names), self.assertRaises(ValueError):
                summarize(io.BytesIO(archive([(p,b"x",tarfile.REGTYPE) for p in names])))

    def test_empty_tar(self):
        result = summarize(io.BytesIO(archive([])))
        self.assertEqual((0,0,[]), (result["file_count"], result["file_bytes"], result["top_30_files"]))

    def test_hash_checked_before_decoder(self):
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            p = Path(tmp)/"sample.deb"
            p.write_bytes(b"not a deb")
            with patch("package_size.subprocess.Popen") as proc:
                with self.assertRaises(ValueError):
                    analyze_deb(p,"0"*64)
                proc.assert_not_called()

    @unittest.skipUnless(shutil.which("dpkg-deb"), "dpkg-deb not installed")
    def test_synthetic_deb_end_to_end_and_invalid_format(self):
        raw = deb(archive([("./opt/ComGu/comgu", b"fiction", tarfile.REGTYPE)]))
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            p = Path(tmp)/"sample.deb"
            p.write_bytes(raw)
            out = analyze_deb(p, hashlib.sha256(raw).hexdigest())
            self.assertEqual(len(raw), out["artifact_bytes"])
            self.assertEqual({"file_count":1,"bytes":7}, out["components"]["electron_executable"])
            p.write_bytes(b"not a deb")
            with self.assertRaises((ValueError, tarfile.TarError, RuntimeError)):
                analyze_deb(p, hashlib.sha256(b"not a deb").hexdigest())

if __name__ == "__main__":
    unittest.main()
