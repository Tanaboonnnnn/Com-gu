"""Draft registered-CI wrapper. No namespace, build, checkout, cache, or upload logic."""
import contextlib
import os
from pathlib import Path
import re
import selectors
import signal
import stat
import subprocess
import sys
import tempfile
import time
import tomllib

SHELL = Path('scripts/rewrite/tauri-shell')
RETAINED = SHELL/'inventory/retained-candidate-proof'
WRAPPER_RECEIPT = 'candidate-metadata.json'
LOCK = '0df8eddb54dda88d6b2e5a63125df7c205309c970d70cd37ef1883d5a3fbfd76'
MANIFEST = '4ef4b6ddfd2ff1e9e96539616d1a1f3c05b717b64fc28ce5c8b061aeee06ecdc'
CANDIDATE = 'afacee9ace64e9e4b0dd5e6bac8590bd6743936e96b4d21c59b99f87bca76201'
SOURCE_PINS = {'candidate': (RETAINED/'candidate.py', CANDIDATE),
               'lock': (SHELL/'Cargo.lock', LOCK), 'manifest': (SHELL/'Cargo.toml', MANIFEST),
               'official-verifier': (SHELL/'inventory/fixed-origin-proof/fixed_origin.py',
                                     '86361c48898711b43a2608816715caf20c88e0117974853b3dca58f8d17c0f77'),
               'archive-parser': (SHELL/'inventory/inventory.py',
                                  'b3e7448ae5aecb39e8c237f69e114e9c4fbdb46aabd932468b395a8822b959da')}
CARGO = 'f5feea24962b670205ff7e8d9d465e4a2444f8e5b741beb063d3060d09c40f7f'
RUSTC = '4b5fa0c9e8728ad557ac46724cfeee63b8e5849dd3c3e93f9f21ff32967730df'
CAP = 256*1024
MAX_TIME = 730.0
CONTROL = (signal.SIGTERM, signal.SIGHUP, signal.SIGINT)
MIB = 1024**2
HEX = re.compile(r'[a-f0-9]{64}',re.ASCII)
REQUIRED = {'GITHUB_REPOSITORY':'Tanaboonnnnn/Com-gu', 'GITHUB_REF':'refs/heads/rewrite/v5-native',
            'GITHUB_EVENT_NAME':'workflow_dispatch','GITHUB_RUN_ATTEMPT':'1','RUNNER_OS':'Linux','RUNNER_ARCH':'X64',
            'COMGU_CANDIDATE_OPT_IN':'true'}


class NoRun(Exception):
    pass


class Cancelled(Exception):
    pass


class Cancellation:
    def __init__(self):
        self.requested=False

    def mark(self,signum,_frame):
        # Do not raise during Popen/fork while the child handle is not yet owned.
        self.requested=True

    def check(self):
        if self.requested:
            raise Cancelled


@contextlib.contextmanager
def cancellation():
    state=Cancellation()
    previous={sig:signal.signal(sig,state.mark) for sig in CONTROL}
    try:
        yield state
    finally:
        for sig,handler in previous.items():
            signal.signal(sig,handler)


def need(ok):
    if not ok:
        raise ValueError('candidate receipt or source did not verify')


def clean_site(env):
    names={'ssl_cert_file','ssl_cert_dir','sslkeylogfile','curl_ca_bundle','requests_ca_bundle','netrc',
           'cargo_http_cainfo','cargo_http_proxy_cainfo','cargo_registry_token','cargo_registries_crates_io_token',
           'ld_preload','ld_library_path','ld_audit'}
    if any(v and (k.lower() in names or k.lower().startswith('openssl_') or '_proxy' in k.lower())
           for k,v in env.items()):
        raise NoRun
    if {signal.SIGALRM,*CONTROL}.intersection(signal.pthread_sigmask(signal.SIG_BLOCK,())):
        raise NoRun


def regular(path):
    rf=os.fdopen(os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK),'rb')
    if not stat.S_ISREG(os.fstat(rf.fileno()).st_mode):
        rf.close(); need(False)
    return rf


def check_file(path,pin,cap,read=False):
    import hashlib
    with regular(path) as f:
        size=os.fstat(f.fileno()).st_size
        need(0<size<=cap)
        if read:
            body=f.read(cap+1); need(len(body)==size and hashlib.sha256(body).hexdigest()==pin)
            return body
        need(hashlib.file_digest(f,'sha256').hexdigest()==pin)


def parse_lock(body):
    rows=tomllib.loads(body.decode('utf-8'))['package']
    registry='registry+https://github.com/rust-lang/crates.io-index'
    selected={f"{p['name']}@{p['version']}" for p in rows if p.get('source')==registry and HEX.fullmatch(p['checksum'])}
    need(len(rows)==368 and len(selected)==367)
    return selected


def parse_json(raw):
    import json
    need(0<len(raw)<=CAP)
    def pairs(items):
        values=dict(items);need(len(values)==len(items));return values
    return json.loads(raw.decode('ascii'),object_pairs_hook=pairs)


def validate(raw,allowed):
    value=parse_json(raw)
    fixed={'result':'PASS','scope':'candidate-metadata-not-kernel-isolation','target':'x86_64-unknown-linux-gnu',
           'lock_sha256':LOCK,'manifest_sha256':MANIFEST,'archives':367,'kernel_quota':'NOT_RUN',
           'kernel_egress':'NOT_RUN','canonical_graph_equivalence':'NOT_RUN','native_build':'NOT_RUN',
           'sbom_redistribution':'NOT_RUN','graph_projection':'identity-context-features-edge-kind-and-target-without-aliases'}
    counts={'compressed_bytes':640*MIB,'expanded_bytes':1536*MIB,'logical_app_bytes':1792*MIB,
            'header_reads':260000,'materialized_members':200000}
    need(isinstance(value,dict) and set(value)==set(fixed)|set(counts)|{'graph_sha256','selected_ids'}
         and all(value[k]==v for k,v in fixed.items()) and type(value['archives']) is int
         and all(type(value[k]) is int and 0<value[k]<=v for k,v in counts.items())
         and value['compressed_bytes']<=value['logical_app_bytes'])
    ids=value['selected_ids']
    need(isinstance(ids,list) and bool(ids) and len(ids)<=367 and all(isinstance(i,str) and i in allowed for i in ids)
         and ids==sorted(set(ids)) and isinstance(value['graph_sha256'],str) and bool(HEX.fullmatch(value['graph_sha256'])))
    return value


def installed(home):
    for name in ('1.100.1-x86_64-unknown-linux-gnu','stable-x86_64-unknown-linux-gnu'):
        root=home/'.rustup/toolchains'/name/'bin'
        cargo,rustc=root/'cargo',root/'rustc'
        try:
            check_file(cargo,CARGO,512*MIB);check_file(rustc,RUSTC,512*MIB)
        except (OSError,ValueError):
            continue
        return cargo,rustc
    return None


def finished(child):
    # Observe without reaping: while the child PID is still ours, its group ID cannot be reused.
    return os.waitid(os.P_PID,child.pid,os.WEXITED|os.WNOHANG|os.WNOWAIT)


def wait_success(child,end,state):
    while True:
        state.check()
        outcome=finished(child)
        if outcome is not None:
            need(outcome.si_code==os.CLD_EXITED and outcome.si_status==0)
            state.check()
            need(child.wait(timeout=max(0.01,end-time.monotonic()))==0)
            state.check()
            return
        remaining=end-time.monotonic();need(remaining>0)
        time.sleep(min(0.1,remaining))


def stop_owned(child):
    if child.returncode is not None:
        return
    # TERM permits candidate.py to unwind its independently supervised worker/Cargo session.
    # A cancellation latch alone never interrupts this bounded TERM -> KILL -> reap cleanup.
    with contextlib.suppress(ProcessLookupError):
        os.killpg(child.pid,signal.SIGTERM)
    end=time.monotonic()+5.0
    while time.monotonic()<end and finished(child) is None:
        time.sleep(0.05)
    with contextlib.suppress(ProcessLookupError):
        os.killpg(child.pid,signal.SIGKILL)
    child.wait(timeout=2.0)


def stock_toolchain(home):
    pair=installed(home)
    if pair is None:
        raise NoRun  # No Rustup command or fallback: image/toolchain drift remains NOT_RUN.
    return pair


def child_output(argv,cwd,state):
    # Full inherited policy: no env -i, unset, new CA or proxy flags. Candidate's own worker guard runs as reviewed.
    state.check()
    child=subprocess.Popen(argv,cwd=cwd,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,
                           close_fds=True,start_new_session=True)
    end=time.monotonic()+MAX_TIME
    result=bytearray()
    try:
        with child.stdout as output, selectors.DefaultSelector() as watch:
            watch.register(output,selectors.EVENT_READ)
            while True:
                state.check()
                left=end-time.monotonic();need(left>0)
                if not watch.select(min(0.1,left)):
                    continue
                block=os.read(output.fileno(),min(65536,CAP-len(result)+1))
                need(len(result)+len(block)<=CAP)
                if not block: break
                result.extend(block)
        wait_success(child,end,state)
    except BaseException:
        stop_owned(child)
        raise
    return bytes(result)


def main():
    try:
        if (len(sys.argv)!=1 or not all(os.environ.get(k)==v for k,v in REQUIRED.items())
                or not (sys.flags.isolated and sys.flags.dont_write_bytecode and sys.flags.no_site)):
            raise NoRun
        clean_site(os.environ)
        home, repo, runner=(Path(os.environ[k]) for k in ('HOME','GITHUB_WORKSPACE','RUNNER_TEMP'))
        head=os.environ['GITHUB_SHA'];need(re.fullmatch(r'[a-f0-9]{40}',head))
        if not all(p.is_absolute() and p.is_dir() and not p.is_symlink() for p in (home,repo,runner)):
            raise NoRun
        need(runner.stat().st_uid==os.getuid())
        paths={name:repo/rel for name,(rel,_) in SOURCE_PINS.items()}
        for name,(_,pin) in SOURCE_PINS.items():
            # Confirm path parents have not been redirected out of the checked-out fixture.
            need(paths[name].resolve()==paths[name])
            body=check_file(paths[name],pin,MIB,read=name=='lock')
            if name=='lock': allowed=parse_lock(body)
        import hashlib,json
        with cancellation() as state, tempfile.TemporaryDirectory(prefix='candidate-private-',dir=runner) as work:
            cwd=Path(work)
            cargo,rustc=stock_toolchain(home)
            argv=[sys.executable,'-I','-B','-S',str(paths['candidate'])]
            for name in ('lock','manifest','official-verifier','archive-parser'):
                argv.extend(('--'+name,str(paths[name])))
            argv.extend(('--cargo',str(cargo),'--rustc',str(rustc),'--scratch',work))
            safe=validate(child_output(argv,cwd,state),allowed)
            receipt={'schema':'comgu-v5-candidate-ci-receipt-v1','git_head':head,'candidate_source_sha256':CANDIDATE,
                     'cargo_sha256':CARGO,'rustc_sha256':RUSTC,'metadata':safe}
            out=(json.dumps(receipt,ensure_ascii=True,separators=(',',':'),sort_keys=True)+'\n').encode('ascii')
            need(len(out)<=CAP)
            state.check()
            destination=runner/'comgu-v5-candidate-receipt'
            destination.mkdir(mode=0o700)
            with (destination/WRAPPER_RECEIPT).open('xb') as f: f.write(out)
            with (destination/(WRAPPER_RECEIPT+'.sha256')).open('x',encoding='ascii') as f:
                f.write(f'{hashlib.sha256(out).hexdigest()}  {WRAPPER_RECEIPT}\n')
            state.check()
            print('Candidate metadata receipt only: validated; kernel isolation and build NOT_RUN.')
            return 0
    except Cancelled:
        print('Candidate metadata NOT_RUN: interrupted; no artifact.')
        return 2
    except NoRun:
        print('Candidate metadata NOT_RUN: approved inputs, direct trust or exact stock toolchain unavailable.')
        return 2
    except (Exception,KeyboardInterrupt):
        print('Candidate metadata FAIL: pinned input, candidate process or receipt did not verify. No artifact.')
        return 1


if __name__=='__main__':
    raise SystemExit(main())
