"""Linux-only fixture tests. No user files, Git commands, browser, network, Cargo or Windows."""
import hashlib
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

HERE=Path(__file__).resolve().parent
RECONSTRUCT=HERE/'materialize.py'
FROZEN=HERE.parent
ORIGINAL=FROZEN/'windows-shell'
OUT='locked-windows-source'
TEXT=('Cargo.lock','Cargo.toml','assets/index.html','assets/styles.css','build.rs',
      'src/launch_lock.rs','src/main.rs','tauri.conf.json')

class TestMaterialize(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='comgu-materializer-tests-',dir='/tmp')
        self.addCleanup(self.temp.cleanup)
        self.base=Path(self.temp.name)
        self.source=self.base/'text'
        self.checkout=self.base/'checkout'
        self.anchor=self.base/'owner-anchor'
        self.source.mkdir(mode=0o700)
        self.anchor.mkdir(mode=0o700)
        (self.checkout/'artwork').mkdir(mode=0o700,parents=True)
        (self.checkout/'.git').mkdir()
        shutil.copyfile(FROZEN/'SOURCE.SHA256',self.source/'SOURCE.SHA256')
        shutil.copyfile(ORIGINAL/'assets/comgu-logo.jpg',self.checkout/'artwork/comgu-logo.jpg')
        for name in TEXT:
            (self.source/name).parent.mkdir(exist_ok=True)
            shutil.copyfile(ORIGINAL/name,self.source/name)
    def invoke(self, source=None, checkout=None, anchor=None, extra=()):
        cmd=[str(RECONSTRUCT),str(source or self.source),str(checkout or self.checkout),str(anchor or self.anchor),*extra]
        return subprocess.run([sys.executable,'-I','-B',*cmd],env={},capture_output=True,check=False,timeout=4)
    def reject(self,r):
        self.assertEqual((r.returncode,r.stdout,r.stderr),(3,b'',b'MATERIALIZE_SOURCE_NOT_VERIFIED\n'))
    def test_exact_private_materialization(self):
        out=self.anchor/OUT
        r=self.invoke()
        self.assertEqual((r.returncode,r.stdout,r.stderr),(0,b'MATERIALIZED_SOURCE_ONLY 10\n',b''))
        self.assertEqual(sorted(p.relative_to(out).as_posix() for p in out.rglob('*') if p.is_file()),
                         sorted(['SOURCE.SHA256',*[p.relative_to(ORIGINAL).as_posix() for p in ORIGINAL.rglob('*') if p.is_file()]]))
        self.assertEqual((out/'SOURCE.SHA256').read_bytes(),(FROZEN/'SOURCE.SHA256').read_bytes())
        for line in (out/'SOURCE.SHA256').read_text().splitlines():
            expected,path=line.split('  ./')
            self.assertEqual(hashlib.sha256((out/path).read_bytes()).hexdigest(),expected)
            self.assertEqual((out/path).read_bytes(),(ORIGINAL/path).read_bytes())
        for p in [out,*out.rglob('*')]:
            self.assertEqual(p.stat().st_uid,os.geteuid())
            self.assertEqual(stat.S_IMODE(p.stat().st_mode),0o700 if p.is_dir() else 0o600)
        self.reject(self.invoke())
        self.assertEqual(len(list(self.anchor.iterdir())),1)
    def test_noncanonical_input_or_extra_binary_fails_before_creation(self):
        lock=self.source/'Cargo.lock'
        lock.write_bytes(lock.read_bytes().replace(b'\n',b'\r\n'))
        self.reject(self.invoke())
        shutil.copyfile(ORIGINAL/'Cargo.lock',lock)
        (self.source/'assets/comgu-logo.jpg').write_bytes(b'unexpected binary')
        self.reject(self.invoke())
        self.assertEqual(list(self.anchor.iterdir()),[])
    def test_wrong_ledger_or_logo_fails_before_creation(self):
        manifest=self.source/'SOURCE.SHA256'
        manifest.write_bytes(manifest.read_bytes().replace(b'Cargo.lock',b'Cargo.l0ck',1))
        self.reject(self.invoke())
        shutil.copyfile(FROZEN/'SOURCE.SHA256',manifest)
        p=self.checkout/'artwork/comgu-logo.jpg'
        p.write_bytes(b'X'+p.read_bytes()[1:])
        self.reject(self.invoke())
        self.assertEqual(list(self.anchor.iterdir()),[])
    def test_symlink_or_fifo_inputs_do_not_follow_or_wait(self):
        logo=self.checkout/'artwork/comgu-logo.jpg'
        logo.unlink(); logo.symlink_to(ORIGINAL/'assets/comgu-logo.jpg')
        self.reject(self.invoke())
        logo.unlink(); shutil.copyfile(ORIGINAL/'assets/comgu-logo.jpg',logo)
        text=self.source/'Cargo.toml'
        text.unlink(); os.mkfifo(text)
        self.reject(self.invoke())
        self.assertEqual(list(self.anchor.iterdir()),[])
    def test_insecure_or_symlink_output_and_repo_anchor_rejected(self):
        self.anchor.chmod(0o755)
        self.reject(self.invoke())
        self.anchor.chmod(0o700)
        alias=self.base/'alias'; alias.symlink_to(self.anchor,target_is_directory=True)
        self.reject(self.invoke(anchor=alias))
        invalid=self.checkout/'private'; invalid.mkdir(mode=0o700)
        self.reject(self.invoke(anchor=invalid))
        alien=self.base/'other' ; alien.mkdir(mode=0o700)
        (alien/'.git').write_text('synthetic worktree')
        hidden=alien/'output' ; hidden.mkdir(mode=0o700)
        self.reject(self.invoke(anchor=hidden))
        self.assertFalse((invalid/OUT).exists() or (hidden/OUT).exists())
    def test_hardlinked_logo_rejected_and_existing_output_not_reused(self):
        logo=self.checkout/'artwork/comgu-logo.jpg'
        duplicate=self.checkout/'artwork/duplicate-link'
        os.link(logo,duplicate)
        self.reject(self.invoke())
        duplicate.unlink()
        old=self.base/'old-directory'; old.mkdir()
        marker=old/'marker'; marker.write_bytes(b'leave untouched')
        (self.anchor/OUT).symlink_to(old,target_is_directory=True)
        self.reject(self.invoke())
        self.assertTrue((self.anchor/OUT).is_symlink())
        self.assertEqual(marker.read_bytes(),b'leave untouched')
        self.assertEqual(len(list(old.iterdir())),1)

    def test_bad_command_has_only_fixed_receipt(self):
        r=self.invoke(extra=('/synthetic/nonpublic-value',))
        self.reject(r)
        self.assertEqual(list(self.anchor.iterdir()),[])

    def test_invalid_base64_literal_never_materializes(self):
        patched=self.base/'bad.py'
        script=RECONSTRUCT.read_text()
        script=script.replace('ICO_BASE64 = (','ICO_BASE64 = (b"!" ',1)
        self.assertNotEqual(script,RECONSTRUCT.read_text())
        patched.write_text(script)
        r=subprocess.run([sys.executable,'-I','-B',str(patched),str(self.source),str(self.checkout),str(self.anchor)],env={},capture_output=True,timeout=4,check=False)
        self.reject(r)
        self.assertEqual(list(self.anchor.iterdir()),[])

if __name__=='__main__':
    unittest.main()
