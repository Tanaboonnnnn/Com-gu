"""Synthetic receipt and toolchain routing only. No CI, Rustup, child or network runs."""
import json
import os
from pathlib import Path
import runpy
import signal
import tempfile
import unittest
from unittest.mock import Mock,call,patch

path=Path(__file__).resolve().parent
D=runpy.run_path(str(path/'run-candidate.py'),run_name='test_wrapper_draft')
G=D['stock_toolchain'].__globals__


class WrapperDraft(unittest.TestCase):
    def safe(self):
        return {'result':'PASS','scope':'candidate-metadata-not-kernel-isolation','target':'x86_64-unknown-linux-gnu',
                'lock_sha256':D['LOCK'],'manifest_sha256':D['MANIFEST'],'archives':367,'kernel_quota':'NOT_RUN',
                'kernel_egress':'NOT_RUN','canonical_graph_equivalence':'NOT_RUN','native_build':'NOT_RUN',
                'sbom_redistribution':'NOT_RUN','graph_projection':'identity-context-features-edge-kind-and-target-without-aliases',
                'compressed_bytes':42,'expanded_bytes':1024,'logical_app_bytes':2048,'header_reads':2,
                'materialized_members':3,'graph_sha256':'a'*64,'selected_ids':['one@1.0.0']}

    def test_exact_allowlist_rejects_malformed_and_false_signoff(self):
        allowed={'one@1.0.0'};good=self.safe()
        self.assertEqual(D['validate'](json.dumps(good).encode(),allowed),good)
        for change in ({'archive':'bad'},{'kernel_egress':'PASS'},{'selected_ids':['../unknown']},
                       {'archives':366},{'logical_app_bytes':1},{'header_reads':True},{'graph_sha256':'bad'}):
            with self.subTest(change=change),self.assertRaises(ValueError):
                D['validate'](json.dumps(dict(good,**change)).encode(),allowed)
        with self.assertRaises(ValueError):
            D['validate'](b'{"result":"PASS","result":"PASS"}',allowed)

    def test_inherited_controls_are_rejected_not_cleared(self):
        for key in ('HTTPS_PROXY','OPENSSL_CONF','SSL_CERT_FILE','CARGO_REGISTRY_TOKEN'):
            with self.subTest(key=key),self.assertRaises(D['NoRun']):
                D['clean_site']({key:'synthetic'})
        with patch.object(signal,'pthread_sigmask',return_value={signal.SIGALRM}),self.assertRaises(D['NoRun']):
            D['clean_site']({})

    def test_exact_installed_toolchain_or_fail_without_fallback_process(self):
        value=(Path('/approved/cargo'),Path('/approved/rustc'))
        fake=Mock(side_effect=AssertionError('no toolchain process should start'))
        with patch.dict(G,{'installed':Mock(side_effect=(value,None))}),patch.object(D['subprocess'],'Popen',fake):
            self.assertEqual(D['stock_toolchain'](Path('/fixture')),value)
            with self.assertRaises(D['NoRun']): D['stock_toolchain'](Path('/fixture'))
        fake.assert_not_called()

    def test_sigint_term_hup_are_latched_and_original_handlers_restored(self):
        for sig in D['CONTROL']:
            previous=signal.getsignal(sig)
            with D['cancellation']() as state:
                self.assertEqual(signal.getsignal(sig),state.mark)
                state.mark(sig,None)
                with self.assertRaises(D['Cancelled']): state.check()
            self.assertEqual(signal.getsignal(sig),previous)

    def test_postspawn_candidate_cancellation_terms_owned_group_then_reaps(self):
        read_fd,write_fd=os.pipe()
        os.close(write_fd)
        child=Mock(pid=411,returncode=None,stdout=os.fdopen(read_fd,'rb'))
        state=D['Cancellation']()
        def fake_spawn(*args,**kw):
            self.assertTrue(kw['start_new_session'])
            state.mark(signal.SIGTERM,None)  # cancellation while spawning, before the caller receives Popen handle
            return child
        with patch.object(D['subprocess'],'Popen',side_effect=fake_spawn), \
                patch.object(os,'killpg') as kill,patch.dict(G,{'finished':lambda _:object()}):
            with self.assertRaises(D['Cancelled']): D['child_output'](['synthetic'],Path('/fixture'),state)
        self.assertEqual(kill.call_args_list,[call(411,signal.SIGTERM),call(411,signal.SIGKILL)])
        child.wait.assert_called_once_with(timeout=2.0)

    def test_presignal_avoids_candidate_spawn_and_inherited_masks_fail(self):
        state=D['Cancellation']();state.mark(signal.SIGINT,None)
        with patch.object(D['subprocess'],'Popen') as spawn:
            with self.assertRaises(D['Cancelled']): D['child_output'](['synthetic'],Path('/fixture'),state)
            spawn.assert_not_called()
        for sig in D['CONTROL']:
            with self.subTest(sig=sig),patch.object(signal,'pthread_sigmask',return_value={sig}):
                with self.assertRaises(D['NoRun']): D['clean_site']({})


if __name__=='__main__':
    unittest.main()
