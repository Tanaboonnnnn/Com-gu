"""Mocked fixed HTTP transport, strictly local old-cache archives, no live access."""
from email.message import Message
import hashlib
import io
import json
import os
import signal
from pathlib import Path
import tarfile
import tempfile
import time
import tomllib
import unittest
from unittest.mock import Mock, call, patch

import candidate as c

HERE=Path(__file__).resolve().parent
INV=c.module(c.content(HERE.parent/'inventory.py',128*1024),c.PARSER,'_test_archive_parser')
HTTP=c.module(c.content(HERE.parent/'fixed-origin-proof'/'fixed_origin.py',128*1024),c.VERIFIER,'_test_http')


class Fake(io.BytesIO):
    status=200
    def __init__(self,raw):
        super().__init__(raw)
        self.headers=Message()


def packed(name,member_kind=tarfile.REGTYPE,long=False):
    raw=io.BytesIO()
    path=name+'/'+('a'*110+'/' if long else '')+'Cargo.toml'
    item=tarfile.TarInfo(path)
    item.type=member_kind
    if member_kind==tarfile.REGTYPE: item.size=3
    if member_kind==tarfile.SYMTYPE: item.linkname='other'
    with tarfile.open(fileobj=raw,mode='w:gz',format=tarfile.PAX_FORMAT) as out:
        out.addfile(item,io.BytesIO(b'abc') if item.size else None)
    return raw.getvalue()


class CandidateTests(unittest.TestCase):
    def setUp(self):
        work=tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.base=Path(work.name).resolve()
        self.archives=self.base/'archives'; self.archives.mkdir()
        self.vendor=self.base/'vendor'; self.vendor.mkdir()
        self.ledger=c.Ledger()

    def test_retains_exact_bytes_once_no_tar_interpretation_at_transport(self):
        raw=b'not interpreted as gzip during the transport stage'
        crate=HTTP.Crate('fixture','1.0.0',c.digest(raw))
        with patch.object(HTTP,'official_get',return_value=Fake(raw)) as mocked:
            path,size=c.retain(HTTP,crate,self.archives,self.ledger,len(raw),time.monotonic()+3)
        mocked.assert_called_once()
        self.assertEqual((path.read_bytes(),size,self.ledger.written,path.stat().st_nlink),(raw,len(raw),len(raw),1))
        self.assertEqual([p.name for p in self.archives.iterdir()],['fixture-1.0.0.crate'])

    def test_bad_hash_or_bounded_overflow_never_publishes_file(self):
        crate=HTTP.Crate('fixture','1.0.0',c.digest(b'expected'))
        for max_bytes,pattern in ((10,'mismatch'),(2,'ceiling')):
            with patch.object(HTTP,'official_get',return_value=Fake(b'actual')):
                with self.assertRaisesRegex(c.Rejected,pattern):
                    c.retain(HTTP,crate,self.archives,self.ledger,max_bytes,time.monotonic()+3)
            self.assertEqual(list(self.archives.iterdir()),[])

    def test_refuses_preexisting_partial_without_deleting_it(self):
        raw=b'fixture'; crate=HTTP.Crate('fixture','1.0.0',c.digest(raw))
        marker=self.archives/'fixture-1.0.0.part'; marker.write_bytes(b'preserve')
        with patch.object(HTTP,'official_get',return_value=Fake(raw)),self.assertRaises(FileExistsError):
            c.retain(HTTP,crate,self.archives,self.ledger,len(raw),time.monotonic()+3)
        self.assertEqual(marker.read_bytes(),b'preserve')

    def test_hash_before_decompress_and_fail_closed_path_and_special_member(self):
        raw=packed('fixture-1.0.0')
        with patch.object(INV,'BoundedGzipTar',side_effect=AssertionError('not reachable')):
            with self.assertRaisesRegex(c.Rejected,'before parsing'):
                c.materialize(INV,raw,HTTP.Crate('fixture','1.0.0','0'*64),self.vendor,self.ledger)
        for name,mode in (('path','../'),('link',tarfile.SYMTYPE)):
            v=self.vendor/name; v.mkdir()
            raw=packed('fixture-1.0.0/..' if name=='path' else 'fixture-1.0.0',
                       tarfile.REGTYPE if name=='path' else mode)
            with self.assertRaisesRegex(c.Rejected,'member path/type/count'):
                c.materialize(INV,raw,HTTP.Crate('fixture','1.0.0',c.digest(raw)),v,self.ledger)

    def test_aggregate_header_byte_and_member_checks(self):
        raw=packed('fixture-1.0.0',long=True)
        crate=HTTP.Crate('fixture','1.0.0',c.digest(raw))
        with patch.object(c,'HEADERS',1),self.assertRaisesRegex(c.Rejected,'header-read ceiling'):
            c.materialize(INV,raw,crate,self.vendor,self.ledger)
        raw=packed('second-1.0.0'); crate=HTTP.Crate('second','1.0.0',c.digest(raw))
        with patch.object(c,'EXPANDED',512),self.assertRaises((c.Rejected,INV.InputError)):
            c.materialize(INV,raw,crate,self.vendor,self.ledger)
        raw=packed('third-1.0.0'); crate=HTTP.Crate('third','1.0.0',c.digest(raw))
        with patch.object(c,'MEMBERS',0),self.assertRaisesRegex(c.Rejected,'member path/type/count'):
            c.materialize(INV,raw,crate,self.vendor,self.ledger)
        raw=packed('fourth-1.0.0'); crate=HTTP.Crate('fourth','1.0.0',c.digest(raw))
        with self.assertRaisesRegex(c.Rejected,'logical scratch'):
            c.materialize(INV,raw,crate,self.vendor,c.Ledger(cap=2))

    def test_denies_dangling_config_and_trust_overrides(self):
        project=self.base/'project';project.mkdir()
        config=project/'.cargo';config.mkdir(); (config/'config').symlink_to('missing')
        with self.assertRaisesRegex(c.Rejected,'Cargo config'):
            c.no_config(project,self.base/'cargo-home')
        with patch.dict(os.environ,{'OPENSSL_CONF':'synthetic confidential test setting'},clear=True):
            with self.assertRaisesRegex(c.Rejected,'no direct run'):
                c.risk_env()

    def test_candidate_receipt_cannot_claim_kernel_or_float_counts(self):
        ids={'fixture@1.0.0'}
        record={'result':'PASS','scope':'candidate-metadata-not-kernel-isolation','target':'x86_64-unknown-linux-gnu',
                'lock_sha256':HTTP.LOCK_SHA,'manifest_sha256':c.MANIFEST,'archives':1,'kernel_quota':'NOT_RUN',
                'kernel_egress':'NOT_RUN','canonical_graph_equivalence':'NOT_RUN','native_build':'NOT_RUN',
                'sbom_redistribution':'NOT_RUN','graph_projection':c.PROJECTION,'compressed_bytes':42,'expanded_bytes':10240,'logical_app_bytes':512,
                'header_reads':2,'materialized_members':1,'graph_sha256':'a'*64,'selected_ids':['fixture@1.0.0']}
        self.assertEqual(c.validate_candidate(record,HTTP,ids),record)
        for key,value in (('kernel_egress','PASS'),('archives',True),('header_reads',1.0),('logical_app_bytes',41),('graph_projection','all-edges'),('selected_ids',['else@1.0.0'])):
            with self.assertRaises(c.Rejected): c.validate_candidate(dict(record,**{key:value}),HTTP,ids)

    def test_manifest_bytes_checked_against_in_memory_digest_not_checksum_file_only(self):
        raw=packed('fixture-1.0.0'); crate=HTTP.Crate('fixture','1.0.0',c.digest(raw))
        pin=c.materialize(INV,raw,crate,self.vendor,self.ledger)
        expected={('fixture','1.0.0'):pin}
        root=self.vendor/'fixture-1.0.0'
        c.verify_vendor_manifests(self.vendor,expected)
        (root/'Cargo.toml').write_bytes(b'changed')
        # Generated manifest/checksum map still declares the original digest.
        saved=json.loads((root/'.cargo-checksum.json').read_bytes())
        self.assertEqual(saved['files']['Cargo.toml'],pin)
        with self.assertRaisesRegex(c.Rejected,'differs from verified archive'):
            c.verify_vendor_manifests(self.vendor,expected)

    def test_managed_metadata_failure_retires_own_group_after_leader_reap(self):
        project=self.base/'owned-project'; project.mkdir()
        home=self.base/'owned-home'; home.mkdir()
        readable,writable=os.pipe()
        os.close(writable)
        child=Mock(returncode=None)
        child.stdout=os.fdopen(readable,'rb')
        def fake_wait(timeout=None):
            child.returncode=9
            return 9
        child.wait.side_effect=fake_wait
        with patch.object(c.subprocess,'Popen',return_value=child), \
                patch.object(c.os,'getsid',return_value=991),patch.object(c.os,'getpgrp',return_value=991), \
                patch.object(c.os,'getpid',return_value=991),patch.object(c.os,'killpg') as kill:
            with self.assertRaisesRegex(c.Rejected,'metadata failed'):
                c.metadata(Path('/never-executed'),Path('/never-executed'),project,self.vendor,home,time.monotonic()+3,managed=True)
            self.assertEqual(child.returncode,9)
            kill.assert_called_once_with(991,signal.SIGKILL)

    def test_critical_worker_timer_and_cancel_signals_fail_if_inherited_blocked(self):
        for sig in (signal.SIGALRM,*c.CANCEL_SIGNALS):
            with self.subTest(sig=sig),patch.object(c.signal,'pthread_sigmask',return_value={sig}) as mask:
                with self.assertRaisesRegex(c.Rejected,'inherited timer/cancel signal block'):
                    c.timer_ready()
                mask.assert_called_once_with(signal.SIG_BLOCK,())
        with patch.object(c.signal,'pthread_sigmask',return_value=set()):
            c.timer_ready()

    def test_nested_worker_first_signal_during_spawn_keeps_handle_and_reaps(self):
        state=c.Cancellation(); child=Mock(pid=901,returncode=None)
        def spawning(*args, **kwargs):
            self.assertTrue(kwargs['start_new_session'] and kwargs['close_fds'])
            state.mark(signal.SIGTERM,None)
            return child
        with patch.object(c.subprocess,'Popen',side_effect=spawning), \
                patch.object(c,'peek_worker',return_value=object()),patch.object(c.os,'killpg') as kill:
            with self.assertRaises(c.Cancelled):
                c.wait_worker(['not-run'],self.base,{},io.BytesIO(),3,state)
        self.assertEqual(kill.call_args_list,[call(901,signal.SIGTERM),call(901,signal.SIGKILL)])
        child.wait.assert_called_once_with(timeout=1.5)

    def test_nested_worker_repeated_signals_cannot_interrupt_owned_group_cleanup(self):
        child=Mock(pid=902,returncode=None)
        with c.cancellation() as state:
            fired=[]
            def during_spawn(*args,**kwargs):
                signal.getsignal(signal.SIGHUP)(signal.SIGHUP,None)
                return child
            def during_cleanup(pid,sig):
                fired.append((pid,sig))
                actual=signal.SIGINT if sig==signal.SIGTERM else signal.SIGHUP
                signal.getsignal(actual)(actual,None)
            with patch.object(c.subprocess,'Popen',side_effect=during_spawn), \
                    patch.object(c,'peek_worker',side_effect=[None,object()]), \
                    patch.object(c.time,'sleep'),patch.object(c.os,'killpg',side_effect=during_cleanup):
                with self.assertRaises(c.Cancelled):
                    c.wait_worker(['not-run'],self.base,{},io.BytesIO(),3,state)
            self.assertTrue(state.requested)
        self.assertEqual(fired,[(902,signal.SIGTERM),(902,signal.SIGKILL)])
        child.wait.assert_called_once_with(timeout=1.5)

    def test_cached_three_fixture_same_acquisition_offline_metadata(self):
        cache=os.environ.get('COMGU_APPROVED_FIXTURE_CACHE')
        prev=os.environ.get('COMGU_APPROVED_FIXTURE_LOCK')
        cargo=os.environ.get('COMGU_APPROVED_CARGO')
        rust=os.environ.get('COMGU_APPROVED_RUSTC')
        if not all((cache,prev,cargo,rust)):
            self.skipTest('caller-provided three-package cache and immutable toolchain required')
        c.binary(Path(cargo),c.CARGO); c.binary(Path(rust),c.RUSTC)
        lock=c.content(Path(prev),65536)
        self.assertEqual(c.digest(lock),'b501f2349cb658670e48ac6cdc602b1b730f39d0611271d5bd0d471a98773e87')
        wanted={'bitflags':'2.13.2','libc':'0.2.192','linux-raw-sys':'0.12.1'}
        pkgs=[p for p in tomllib.loads(lock.decode())['package'] if wanted.get(p['name'])==p['version']]
        locked={(p['name'],p['version']):p['checksum'] for p in pkgs}
        self.assertEqual(len(locked),3)
        lock_body=('version = 4\n\n[[package]]\nname = "offline-directory-proof"\nversion = "0.1.0"\n'
                   'dependencies = ["bitflags", "libc", "linux-raw-sys"]\n'+''.join('\n[[package]]\n'+''.join(
                       f'{k} = "{p[k]}"\n' for k in ('name','version','source','checksum')) for p in pkgs)).encode()
        manifest=b'''[package]
name = "offline-directory-proof"
version = "0.1.0"
edition = "2021"
publish = false
[dependencies]
bitflags = { version = "=2.13.2", features = ["std"] }
[target.'cfg(target_os = "linux")'.dependencies]
libc = "=0.2.192"
[build-dependencies]
linux-raw-sys = "=0.12.1"
'''
        source=Path(cache)/'cache'/'index.crates.io-1949cf8c6b5b557f'
        project=self.base/'project'
        ledger=c.plan_inputs(project,self.base,{'Cargo.toml':manifest,'Cargo.lock':lock_body})
        seen=[]
        manifest_digests={}
        for (name,version),pin in sorted(locked.items()):
            crate=HTTP.Crate(name,version,pin); stem=name+'-'+version
            raw=c.content(source/(stem+'.crate'),HTTP.MAX_ARCHIVE)
            with patch.object(HTTP,'official_get',return_value=Fake(raw)) as mock:
                path,size=c.retain(HTTP,crate,self.archives,ledger,HTTP.MAX_ARCHIVE,time.monotonic()+5)
            mock.assert_called_once()
            manifest_digests[name,version]=c.materialize(INV,c.content(path,HTTP.MAX_ARCHIVE),crate,self.vendor,ledger)
            seen.append(size)
        home=self.base/'metadata-home';home.mkdir()
        c.verify_vendor_manifests(self.vendor,manifest_digests)
        data=c.metadata(Path(cargo),Path(rust),project,self.vendor,home,time.monotonic()+20)
        c.verify_vendor_manifests(self.vendor,manifest_digests)
        with patch.object(INV,'ROOT',('offline-directory-proof','0.1.0')),patch.object(INV,'PINS',set(locked)):
            graph,selected=c.graph_receipt(INV,data,locked,project,self.vendor,manifest_digests)
        self.assertEqual((project/'Cargo.lock').read_bytes(),lock_body)
        self.assertEqual((project/'Cargo.toml').read_bytes(),manifest)
        self.assertEqual(len(selected),3)
        self.assertEqual(len(graph),64)
        self.assertGreater(ledger.expanded,sum(seen))
        self.assertGreater(ledger.header_reads,ledger.members)
        self.assertFalse((home/'target').exists())
        print(json.dumps({'scope':'three-package-cached-mocked-transport-only','graph_sha256':graph,
                          'selected_ids':selected,'graph_projection':c.PROJECTION,'headers':ledger.header_reads,'members':ledger.members,
                          'compressed_bytes':sum(seen),'expanded_bytes':ledger.expanded,'logical_app_bytes':ledger.written},sort_keys=True))


if __name__=='__main__':
    unittest.main()
