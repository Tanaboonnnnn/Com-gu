"""Offline ingress tests with inert firewall-style HTTP doubles only."""
import hashlib
import io
import pathlib
import runpy
import subprocess
import time
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
EXP = runpy.run_path(str(HERE/"ingress.py"))
G = EXP["fetch_one"].__globals__
Rejected = G["Rejected"]


class Response:
    def __init__(self, data, status=200, headers=None):
        self.status=status
        self.io=io.BytesIO(data)
        self.asks=[]
        self.headers=headers if headers is not None else [("Content-Length",str(len(data)))]

    def getheaders(self):
        return self.headers

    def read1(self,n):
        self.asks.append(n)
        return self.io.read(n)

    def __enter__(self):
        return self

    def __exit__(self,*args):
        return None


def pin(path,data):
    return (path,len(data),hashlib.sha256(data).hexdigest())


class TestIngress(unittest.TestCase):
    def setUp(self):
        self.one = pin(G["WANTED"][0][0],b"abc")

    def body(self,r,target=None):
        con=mock.Mock()
        con.getresponse.return_value=r
        fixed=target or self.one
        with mock.patch.dict(G,{"WANTED":(fixed,)}) as env, \
             mock.patch.object(env["ssl"],"SSLContext") as c, \
             mock.patch.object(env["http"].client,"HTTPSConnection",return_value=con) as h:
            try:
                return G["fetch_one"](fixed,time.monotonic()+25)
            finally:
                c.return_value.load_verify_locations.assert_called_once_with(cafile=G["CAFILE"])
                h.assert_called_once_with(G["HOST"],443,context=c.return_value,timeout=6)
                con.request.assert_called_once_with("GET",fixed[0],headers={"Accept-Encoding":"identity","Connection":"close"})
                con.close.assert_called_once()

    def test_frozen_paths_and_module_pins(self):
        m=G["read_projector"]()
        self.assertEqual(G["TOTAL"],22361972)
        self.assertEqual(tuple(("https://"+G["HOST"]+a,s,h) for a,s,h in G["WANTED"]),
                         tuple((p.url,p.size,p.sha256) for p in m.PINS))
        self.assertEqual([p[0].split("/dists/")[1].split("/")[0] for p in G["WANTED"]],
                         ["noble","noble","noble-updates","noble-updates","noble-security","noble-security"])

    def test_cl_and_no_sentinel_or_following_bytes(self):
        r=Response(b"abcNOT_PART_OF_DECLARED_MESSAGE",headers=[("Content-Length","3")])
        self.assertEqual(self.body(r),b"abc")
        self.assertEqual(r.asks,[3])
        self.assertEqual(r.io.read(),b"NOT_PART_OF_DECLARED_MESSAGE")

    def test_hostile_framing_and_truncation(self):
        for data,code,headers,why in [
            (b"abc",302,[("Content-Length","3"),("Location","https://example.invalid")],"NON_200"),
            (b"abc",206,[("Content-Length","3")],"NON_200"),
            (b"abc",200,[("Content-Length","3"),("CONTENT-LENGTH","3")],"DUPLICATE"),
            (b"abc",200,[("Content-Length","3"),("Transfer-Encoding","chunked")],"UNSUPPORTED_FRAMING"),
            (b"abc",200,[("Content-Length","3"),("Content-Range","bytes 0-2/3")],"UNSUPPORTED_FRAMING"),
            (b"abc",200,[("Content-Length","3"),("Content-Encoding","gzip")],"ENCODING"),
            (b"abc",200,[("Content-Length","4")],"UNEXPECTED_CONTENT_LENGTH"),
            (b"abc",200,[],"UNEXPECTED_CONTENT_LENGTH"),
            (b"ab",200,[("Content-Length","3")],"HTTP_SHORT_OR_EXCESS"),
            (b"abd",200,[("Content-Length","3")],"INDEX_DIGEST"),
        ]:
            with self.subTest(why=why):
                r=Response(data,code,headers)
                with self.assertRaisesRegex(Rejected,why):self.body(r)
                self.assertLessEqual(sum(r.asks),4)  # last attempted empty byte on truncation only
                self.assertLessEqual(r.io.tell(),3)

    def test_unapproved_paths_without_ssl_or_network_calls(self):
        for p in (
            "/ubuntu/20261221T000000Z/dists/noble-security/InRelease",
            G["WANTED"][0][0]+"?retry",
            "/ubuntu/pool/universe/private.deb",
        ):
            with mock.patch.object(G["ssl"],"SSLContext") as no_tls, \
                 mock.patch.object(G["http"].client,"HTTPSConnection") as no_net:
                with self.assertRaisesRegex(Rejected,"OUT_OF_SCOPE_INDEX"):
                    G["fetch_one"](pin(p,b"abc"),time.monotonic()+25)
                no_tls.assert_not_called()
                no_net.assert_not_called()

    def test_hard_stop_permember_and_project_only_after_ordered_six(self):
        fake=[bytes([97+j])*(j+1) for j in range(6)]
        ordered=tuple(pin(p[0],b) for p,b in zip(G["WANTED"],fake,strict=True))
        solver=mock.Mock(return_value={"status":"synthetic result","apt_transaction":"NOT_RUN"})
        pro=mock.Mock(project=solver)
        pro.Rejected=Rejected
        fetch=mock.Mock(side_effect=fake)
        with mock.patch.dict(G,{"WANTED":ordered,"TOTAL":sum(map(len,fake)),"fetch_one":fetch}):
            self.assertEqual(G["receive_and_project"](pro)["apt_transaction"],"NOT_RUN")
        self.assertEqual([x.args[0] for x in fetch.call_args_list],list(ordered))
        solver.assert_called_once_with(tuple(fake))
        for failing in (1,4,6):
            calls=mock.Mock(side_effect=fake[:failing-1]+[Rejected("INDEX_DIGEST")])
            solver.reset_mock()
            with mock.patch.dict(G,{"WANTED":ordered,"TOTAL":sum(map(len,fake)),"fetch_one":calls}):
                with self.assertRaisesRegex(Rejected, f"member-{failing}::INDEX_DIGEST"):
                    G["receive_and_project"](pro)
            self.assertEqual(calls.call_count,failing)
            solver.assert_not_called()

    def test_wrapper_and_direct_wrong_mode_no_execution(self):
        w=HERE/"ingress_wrapper.sh"
        subprocess.run(["/bin/bash","-n",str(w)],check=True)
        p=subprocess.run(["/bin/bash",str(w),"--inert-mock-wrong-mode"],
                         env={"PATH":"/usr/bin:/bin","LC_ALL":"C"},capture_output=True,text=True,timeout=3)
        self.assertEqual(p.returncode,1)
        self.assertEqual(p.stderr.strip(),"NO_SIX_INDEX_RECEIPT::wrapper::UNREVIEWED_JOB")
        self.assertFalse(p.stdout)
        p=subprocess.run(["/usr/bin/python3","-I","-B",str(HERE/"ingress.py"),"--inert-mock-wrong-mode"],
                         env={"PATH":"/usr/bin:/bin","LC_ALL":"C"},capture_output=True,text=True,timeout=3)
        self.assertEqual(p.returncode,1)
        self.assertEqual(p.stderr.strip(),"NO_SIX_INDEX_RECEIPT::guard::UNREVIEWED_ENTRY")
        self.assertFalse(p.stdout)


if __name__=="__main__":
    unittest.main()
