"""Inert data fixtures only. No real indexes, inputs, signatures, or network."""
import dataclasses
import hashlib
import lzma
import pathlib
import runpy
import time
import unittest
from unittest import mock

g=runpy.run_path(str(pathlib.Path(__file__).with_name("index_receipts.py")))
m=g["project"].__globals__
Pin=m["Pin"]
Reject=m["Rejected"]
NAME="libwebkit2gtk-4.1-dev"


def record(name=NAME,arch="amd64",version="2.52.6-0ubuntu0.24.04.1",tail=""):
    return (f"Package: {name}\nArchitecture: {arch}\nVersion: {version}\n"
            "Depends: libgtk-3-dev, libjavascriptcoregtk-4.1-dev (>= 2.4)\n"
            "Pre-Depends: sample-a | sample-b\n"
            "Filename: opaque signed value not used\n"+tail+"\n").encode()


def local_pin(b, slot=0, component="main"):
    return Pin(slot,component,len(b),hashlib.sha256(b).hexdigest())


def limits():
    return time.monotonic()+30,time.process_time()+20


class TestInertProjection(unittest.TestCase):
    def prepare(self):
        bodies=[];pins=[]
        for i,p in enumerate(m["PINS"]):
            native=record(NAME,version=f"4.0-{i}")
            all_only=record("libgtk-3-dev","all",version=f"1.0-{i}")
            non_target=record("unrelated-package",version=f"2.0-{i}")
            body=lzma.compress(native+all_only+non_target)
            bodies.append(body);pins.append(local_pin(body,p.release_slot,p.component))
        return tuple(bodies),tuple(pins)

    def test_frozen_plan_only_six_exact_urls_and_sizes(self):
        self.assertEqual(len(m["PINS"]),6)
        self.assertEqual(sum(p.size for p in m["PINS"]),22361972)
        expected=["https://snapshot.ubuntu.com/ubuntu/20261221T000000Z/dists/"+s+"/"+c+"/binary-amd64/Packages.xz"
                  for s in ("noble","noble-updates","noble-security") for c in ("main","universe")]
        self.assertEqual([p.url for p in m["PINS"]],expected)

    def test_six_projected_receipts_no_selected_versions_or_paths(self):
        data,pins=self.prepare()
        with mock.patch.dict(m,{"PINS":pins,"TOTAL_COMPRESSED":sum(map(len,data))}):
            r=m["project"](data)
        self.assertEqual(r["projected_package_names_present"],[NAME])
        self.assertIn("libgtk-3-dev",r["projected_package_names_missing"])
        self.assertEqual(r["apt_transaction"],"NOT_RUN")
        self.assertEqual(r["installed_status"],"NOT_ACCESSED")
        self.assertEqual(len(r["members_in_order"]),6)
        for i,one in enumerate(r["members_in_order"]):
            self.assertEqual(one["decoded_observed_sha256_not_separately_signed"],
                             hashlib.sha256(lzma.decompress(data[i])).hexdigest())
            values=one["selected_records"]
            self.assertEqual([(x["package"],x["architecture"],x["version"]) for x in values],[(NAME,"amd64",f"4.0-{i}")])
            self.assertIn("pre-depends",values[0]["declared_relations_not_solved"])
            self.assertNotIn("Filename",str(values));self.assertNotIn("opaque signed value",str(values))
            self.assertNotIn("all",str(values[0]["architecture"]))

    def test_exact_size_and_hash_all_before_any_decoder(self):
        data,pins=self.prepare()
        other=bytes([data[-1][0]^1])+data[-1][1:]
        with mock.patch.dict(m,{"PINS":pins,"TOTAL_COMPRESSED":sum(map(len,data)),"inspect_verified":mock.Mock()}):
            with self.assertRaisesRegex(Reject,"COMPRESSED_SHA256"):
                m["project"](data[:-1]+(other,))
            m["inspect_verified"].assert_not_called()
            with self.assertRaisesRegex(Reject,"TOTAL_COMPRESSED_SIZE"):
                m["project"](data[:-1]+(other[:-1],))
            m["inspect_verified"].assert_not_called()
            with self.assertRaisesRegex(Reject,"REQUIRED_SIX_INDEXES"):
                m["project"](data[:-1])
            m["inspect_verified"].assert_not_called()

    def test_xz_caps_memory_eof_integrity_cpu(self):
        plain=b"safe inert text\n"; zipped=lzma.compress(plain); wall,cpu=limits()
        self.assertEqual(b"".join(m["chunks_xz"](zipped,100,wall,cpu)),plain)
        with self.assertRaisesRegex(Reject,"XZ_EXPANDED_LIMIT"):
            list(m["chunks_xz"](zipped,len(plain)-1,wall,cpu))
        for bad in (zipped+zipped,zipped+b"data"):
            with self.assertRaisesRegex(Reject,"XZ_STREAM_OR_TRAILING"):
                list(m["chunks_xz"](bad,200,wall,cpu))
        with self.assertRaisesRegex(Reject,"XZ_TRUNCATED"):
            list(m["chunks_xz"](zipped[:-1],200,wall,cpu))
        with self.assertRaisesRegex(Reject,"CPU_BUDGET"):
            list(m["chunks_xz"](zipped,200,wall,time.process_time()-1))
        with self.assertRaisesRegex(Reject,"XZ_CHECK"):
            list(m["chunks_xz"](lzma.compress(plain,check=lzma.CHECK_NONE),200,wall,cpu))
        with mock.patch.dict(m,{"XZ_MEMORY":1}):
            with self.assertRaisesRegex(Reject,"XZ_DECODE_OR_MEMORY_LIMIT"):
                list(m["chunks_xz"](zipped,200,wall,cpu))

    def make(self,b,lim=262144):
        z=lzma.compress(b)
        w,c=limits()
        return m["inspect_verified"](z,local_pin(z),lim,w,c)

    def test_ambiguous_invalid_records_rejected_exact_name(self):
        for b,reason in (
            (record(tail="Package: other\n"),"PACKAGE_NAME_AMBIGUOUS"),
            (record(tail="Version: 1\n"),"DUPLICATE_OR_OVERSIZE_PACKAGE_FIELD"),
            (record(arch="arm64"),"PACKAGE_ARCHITECTURE"),
            (record(version="x bad"),"PACKAGE_TUPLE"),
            (record(tail="Irrelevant field lacking colon\n"),"SELECTED_PACKAGE_FIELD"),
            (record(tail="Breaks: bad☺\n"),"PACKAGE_FIELD_CONTROL"),
            (record(tail="Conflicts: bad\n\t"+b"\xff".decode("latin-1")+"\n").replace(b"\xc3\xbf",b"\xff"),"PACKAGE_FIELD_NON_ASCII"),
            (record()+record(),"DUPLICATE_OR_MANY_TARGET_VERSIONS"),
        ):
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(Reject,reason):
                    self.make(b)
        self.assertFalse(self.make(record(NAME+"-docs"))["selected_records"])

    def test_line_record_and_relations_capped(self):
        with self.assertRaisesRegex(Reject,"INDEX_LINE_INVALID"):
            self.make(record()+b"Q"*8193+b"\n")
        with self.assertRaisesRegex(Reject,"INDEX_RECORD_LIMIT"):
            self.make((b"Unknown: "+b"Q"*7000+b"\n")*19+b"\n")
        with self.assertRaisesRegex(Reject,"DUPLICATE_OR_OVERSIZE_PACKAGE_FIELD"):
            self.make(record(tail="Conflicts: "+"p"*2049+"\n"))
        with self.assertRaisesRegex(Reject,"RELATION_TOKEN_BUDGET"):
            self.make(record(tail="Conflicts: "+",".join("p"+str(i) for i in range(130))+"\n"))

    def test_index_lines_true_crlf_or_valid_eof_not_raw_final_cr(self):
        b=record()
        self.assertEqual(self.make(b)["selected_records"],self.make(b.replace(b"\n",b"\r\n"))["selected_records"])
        self.assertEqual(self.make(b)["selected_records"],self.make(b.rstrip(b"\n"))["selected_records"])
        with self.assertRaisesRegex(Reject,"INDEX_LINE_INVALID"):
            self.make(b.rstrip(b"\n")+b"\r")

    def test_stream_split_crlf_at_exact_normalized_line_cap(self):
        cap=m["MAX_LINE"]
        line=b"x"*cap
        frame=m["index_lines"]
        self.assertEqual(list(frame([line+b"\r",b"\n"])),[line])
        self.assertEqual(list(frame([line,b"\r",b"",b"\n"])),[line])
        with self.assertRaisesRegex(Reject,"INDEX_LINE_INVALID"):
            list(frame([line+b"\r"]))
        with self.assertRaisesRegex(Reject,"INDEX_LINE_LIMIT"):
            list(frame([line+b"z\r",b"\n"]))
        with self.assertRaisesRegex(Reject,"INDEX_LINE_INVALID"):
            list(frame([line+b"\r",b"\r\n"]))
        with self.assertRaisesRegex(Reject,"INDEX_LINE_INVALID"):
            list(frame([line[:-1]+b"\r",b"q\n"]))


if __name__=="__main__":
    unittest.main()
