"""Candidate-only single acquisition + offline Cargo metadata. Not a kernel sandbox."""
import argparse
import contextlib
import os
from pathlib import Path
import resource
import selectors
import signal
import stat
import subprocess
import sys
import tempfile
import time
import types

VERIFIER = '86361c48898711b43a2608816715caf20c88e0117974853b3dca58f8d17c0f77'
PARSER = 'b3e7448ae5aecb39e8c237f69e114e9c4fbdb46aabd932468b395a8822b959da'
CARGO = 'f5feea24962b670205ff7e8d9d465e4a2444f8e5b741beb063d3060d09c40f7f'
RUSTC = '4b5fa0c9e8728ad557ac46724cfeee63b8e5849dd3c3e93f9f21ff32967730df'
MANIFEST = '4ef4b6ddfd2ff1e9e96539616d1a1f3c05b717b64fc28ce5c8b061aeee06ecdc'
MIB = 1024**2
APP_CAP, EXPANDED, HEADERS, MEMBERS = 1792*MIB, 1536*MIB, 260000, 200000
META_CAP, RECEIPT_CAP, WALL = 16*MIB, 256*1024, 690.0
MANIFEST_CAP = 2*MIB
PROJECTION = 'identity-context-features-edge-kind-and-target-without-aliases'
CANCEL_SIGNALS = (signal.SIGTERM,signal.SIGHUP,signal.SIGINT)
BOOTSTRAP = '''
import importlib.util,sys
spec=importlib.util.spec_from_file_location('_candidate_worker',sys.argv[1]); mod=importlib.util.module_from_spec(spec)
sys.modules[spec.name]=mod; spec.loader.exec_module(mod)
raise SystemExit(mod.worker(int(sys.argv[2]),sys.argv[3],sys.argv[4]))
'''


class Rejected(Exception):
    pass


class Cancelled(Exception):
    pass


def need(ok, reason='candidate stage check failed'):
    if not ok:
        raise Rejected(reason)


def risk_env():
    stop = {'ssl_cert_file','ssl_cert_dir','sslkeylogfile','curl_ca_bundle','requests_ca_bundle','netrc',
            'cargo_http_cainfo','cargo_http_proxy_cainfo','cargo_registry_token','cargo_registries_crates_io_token',
            'ld_preload','ld_library_path','ld_audit'}
    need(not any(v and (k.lower() in stop or k.lower().startswith('openssl_') or '_proxy' in k.lower())
                 for k,v in os.environ.items()), 'proxy or custom trust environment; no direct run')


def timer_ready():
    # SIG_BLOCK with an empty set observes the inherited mask without changing any signal.
    need(not {signal.SIGALRM,*CANCEL_SIGNALS}.intersection(signal.pthread_sigmask(signal.SIG_BLOCK, ())),
         'inherited timer/cancel signal block; no candidate run')


class Cancellation:
    def __init__(self):
        self.requested=False

    def mark(self,signum,frame):
        # Never throw through Popen or cleanup: only an owned handle may receive cancellation.
        self.requested=True

    def check(self):
        if self.requested:
            raise Cancelled


@contextlib.contextmanager
def cancellation():
    state=Cancellation()
    previous={sig:signal.signal(sig,state.mark) for sig in CANCEL_SIGNALS}
    try:
        yield state
    finally:
        for sig,handler in previous.items():
            signal.signal(sig,handler)


def peek_worker(child):
    # Wait without reaping so the exact owned child/group identifier cannot be reused.
    return os.waitid(os.P_PID,child.pid,os.WEXITED|os.WNOHANG|os.WNOWAIT)


def stop_worker(child):
    if child.returncode is not None:
        return
    with contextlib.suppress(ProcessLookupError):
        os.killpg(child.pid,signal.SIGTERM)
    limit=time.monotonic()+2.0
    while time.monotonic()<limit and peek_worker(child) is None:
        time.sleep(0.05)
    with contextlib.suppress(ProcessLookupError):
        os.killpg(child.pid,signal.SIGKILL)
    child.wait(timeout=1.5)


def wait_worker(command,root,env,output,wall,state):
    child=None
    try:
        state.check()
        child=subprocess.Popen(command,cwd=root,env=env,stdin=subprocess.DEVNULL,stdout=output,
                               stderr=subprocess.DEVNULL,start_new_session=True,close_fds=True)
        limit=time.monotonic()+wall
        while True:
            state.check()
            observed=peek_worker(child)
            if observed is not None:
                need(observed.si_code==os.CLD_EXITED and observed.si_status==0,'candidate worker failed or was interrupted')
                state.check()
                code=child.wait(timeout=max(0.01,limit-time.monotonic()))
                state.check()
                return code
            left=limit-time.monotonic()
            need(left>0,'candidate worker deadline')
            time.sleep(min(0.1,left))
    except BaseException:
        if child is not None:
            stop_worker(child)
        raise


def regular(path):
    stream = os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb')
    if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
        stream.close()
        raise Rejected('expected regular input')
    return stream


def content(path, limit):
    with regular(path) as stream:
        body = stream.read(limit+1)
    need(len(body) <= limit, 'bounded input too large')
    return body


def digest(data):
    import hashlib
    return hashlib.sha256(data).hexdigest()


def module(raw, pin, name):
    need(digest(raw) == pin, 'reviewed module pin mismatch')
    m = types.ModuleType(name)
    sys.modules[name] = m
    exec(compile(raw, '<reviewed pinned module>', 'exec'), m.__dict__)
    return m


def binary(path, pin):
    import hashlib
    need(path.is_absolute(), 'approved absolute toolchain required')
    with regular(path) as stream:
        need(0 < os.fstat(stream.fileno()).st_size <= 512*MIB, 'toolchain bytes outside expected bound')
        need(hashlib.file_digest(stream,'sha256').hexdigest() == pin, 'toolchain pin mismatch')


class Ledger:
    """Counts cumulative named application writes, not firmware/OS or Cargo side writes."""
    def __init__(self, cap=APP_CAP):
        self.cap, self.written, self.expanded, self.header_reads, self.members = cap, 0, 0, 0, 0

    def bill(self, size):
        need(0 <= size <= self.cap - self.written, 'application logical scratch ceiling')
        self.written += size

    def write(self, dest, body):
        self.bill(len(body))
        dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with dest.open('xb') as out:
            out.write(body)


def retain(transport, crate, directory, ledger, ceiling, deadline):
    """ONE fixed-origin GET, no archive parser; exclusive private promotion after exact SHA."""
    import hashlib
    base = f'{crate.name}-{crate.version}'
    crate.path()  # same strict percent-free path guard before constructing names
    need(ceiling > 0, 'aggregate compressed bytes exhausted')
    deadline = min(deadline, time.monotonic() + transport.REQUEST_SECONDS)
    tmp, dest = directory/(base+'.part'), directory/(base+'.crate')
    created = False
    try:
        hashed, size = hashlib.sha256(), 0
        with transport.official_get(crate, deadline) as response, tmp.open('xb') as out:
            created = True
            transport.left(deadline)
            expected = transport.headers(response, ceiling)
            while True:
                transport.left(deadline)
                block = response.read1(min(transport.CHUNK, ceiling-size+1))
                transport.left(deadline)
                if not block:
                    break
                need(size+len(block) <= ceiling, 'compressed stream or total ceiling')
                ledger.bill(len(block))
                out.write(block)
                hashed.update(block)
                size += len(block)
            need(size > 0 and (expected is None or expected == size) and hashed.hexdigest() == crate.digest,
                 'archive hash or HTTP length mismatch')
        os.link(tmp, dest, follow_symlinks=False)  # exclusive name publication; tmp unlink restores one link
        return dest, size
    finally:
        if created:
            tmp.unlink(missing_ok=True)


def materialize(inv, blob, crate, vendor, ledger):
    import hashlib, io, json, tarfile
    crate.path()
    need(0 < len(blob) <= 64*MIB and digest(blob) == crate.digest, 'retained SHA mismatch before parsing')
    room = min(inv.MAX_EXPANDED, EXPANDED-ledger.expanded)
    need(room > 0, 'aggregate decompressed byte ceiling')

    class CountingStream(inv.BoundedGzipTar):
        def read(self, size):
            # CPython tarfile reads a header in 512-byte records. Count every such read conservatively,
            # including metadata/terminal records and any coincidentally 512-byte payload chunks.
            if size == tarfile.BLOCKSIZE:
                need(ledger.header_reads < HEADERS, 'aggregate tar header-read ceiling')
                ledger.header_reads += 1
            return super().read(size)

    stem = f'{crate.name}-{crate.version}'
    base = vendor/stem
    base.mkdir(mode=0o700)
    files = {}
    bounded = CountingStream(io.BytesIO(blob), room)
    with tarfile.open(fileobj=bounded, mode='r:') as tar:
        for member in tar:
            rel = member.name.removeprefix(stem+'/')
            need(ledger.members < MEMBERS and len(files) < inv.MAX_MEMBERS and member.name.startswith(stem+'/')
                 and inv.safe_archive_name(rel) and len(rel.split('/')) <= 24
                 and member.type in {tarfile.REGTYPE, tarfile.AREGTYPE} and member.sparse is None
                 and not member.linkname and rel != '.cargo-checksum.json' and rel not in files,
                 'unsupported archive member path/type/count')
            ledger.members += 1
            need(rel!='Cargo.toml' or 0<member.size<=MANIFEST_CAP,'vendor manifest exceeds accepted byte bound')
            ledger.bill(member.size)
            dest = base/rel
            dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            remaining, check = member.size, hashlib.sha256()
            with dest.open('xb') as out:
                while remaining:
                    block = bounded.read(min(inv.STREAM_CHUNK, remaining))
                    need(bool(block), 'truncated archive payload')
                    out.write(block)
                    check.update(block)
                    remaining -= len(block)
            files[rel] = check.hexdigest()
    bounded.finish()
    ledger.expanded += bounded.pos
    need('Cargo.toml' in files, 'package manifest missing')
    ledger.write(base/'.cargo-checksum.json', json.dumps({'package':crate.digest,'files':files},
                                                        separators=(',',':')).encode('ascii'))
    return files['Cargo.toml']


def verify_vendor_manifests(vendor, expected):
    # Compare the trusted digest captured during extraction to the actual regular snapshot.
    for (name,version),pin in expected.items():
        need(digest(content(vendor/f'{name}-{version}'/'Cargo.toml',MANIFEST_CAP))==pin,
             'vendor manifest differs from verified archive bytes')


def no_config(project, cargo_home):
    for parent in (*project.parents, project, cargo_home):
        path = parent if parent == cargo_home else parent/'.cargo'
        need(not path.is_symlink() and all(not os.path.lexists(path/n) for n in ('config','config.toml')),
             'unexpected Cargo config')


def metadata(cargo, rustc, project, vendor, home, deadline, managed=False):
    import json
    need(not managed or os.getsid(0)==os.getpgrp()==os.getpid(),'managed Cargo requires worker-owned session')
    cargo_home = home/'cargo-home'
    for folder in (cargo_home, home/'user', home/'tmp'):
        folder.mkdir(mode=0o700)
    no_config(project,cargo_home)
    env={'PATH':'/usr/bin:/bin','LANG':'C','CARGO_HOME':str(cargo_home),'HOME':str(home/'user'),
         'TMPDIR':str(home/'tmp'),'CARGO_NET_OFFLINE':'true','CARGO_TARGET_DIR':str(home/'target'),
         'RUSTC':str(rustc),'CARGO_CACHE_AUTO_CLEAN_FREQUENCY':'never'}
    argv=[str(cargo),'metadata','--locked','--offline','--format-version','1','--filter-platform',
          'x86_64-unknown-linux-gnu','--config','source.crates-io.replace-with="verified-directory"',
          '--config',f'source.verified-directory.directory={json.dumps(str(vendor))}']
    child=subprocess.Popen(argv,cwd=project,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL,close_fds=True,start_new_session=not managed)
    try:
        with child.stdout as output, selectors.DefaultSelector() as watch:
            watch.register(output,selectors.EVENT_READ)
            body=bytearray()
            while True:
                left=deadline-time.monotonic()
                need(left>0 and watch.select(left),'offline metadata deadline')
                block=os.read(output.fileno(),min(65536,META_CAP-len(body)+1))
                need(len(body)+len(block)<=META_CAP,'metadata stdout ceiling')
                if not block:
                    break
                body.extend(block)
            need(child.wait(timeout=max(0,deadline-time.monotonic()))==0,'offline metadata failed')
        need(not os.path.lexists(home/'target'),'metadata unexpectedly wrote build output')
        return json.loads(body)
    except BaseException:
        # The managed group is still ours while this worker is alive; a failed Cargo leader
        # may already be reaped yet leave Rustc descendants in the group. Kill on every error.
        if managed:
            os.killpg(os.getpgrp(),signal.SIGKILL)
        elif child.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(child.pid,signal.SIGKILL)
            child.wait()
        raise


def graph_receipt(inv, data, locked, project, vendor, manifest_digests):
    import json, re
    packages,nodes,contexts=inv.graph(data,locked)
    root=data['resolve']['root']
    identities={}
    for key,p in packages.items():
        name,version=p['name'],p['version']
        if key==root:
            need(Path(p['manifest_path'])==project/'Cargo.toml','unexpected root manifest')
        else:
            need(p['source']==inv.REGISTRY and (name,version) in locked
                 and Path(p['manifest_path'])==vendor/f'{name}-{version}'/'Cargo.toml','unverified metadata manifest origin')
            cfg=json.loads(content(vendor/f'{name}-{version}'/'.cargo-checksum.json',24*MIB))
            need(cfg['package']==locked[name,version] and cfg['files'].get('Cargo.toml')==manifest_digests[name,version],
                 'vendor checksum replacement drift')
        identities[key]=f'{name}@{version}'
    need(len(set(identities.values()))==len(identities),'duplicate logical metadata identities')
    safe=[]
    for current in [root,*contexts]:
        node=nodes[current]
        features=sorted(node['features'])
        need(len(features)<=1024 and all(isinstance(f,str) and re.fullmatch(r'[A-Za-z0-9_.+:/-]{1,128}',f) for f in features),
             'unexpected feature metadata')
        edges=sorted((identities[d['pkg']], k['kind'] or 'normal', k.get('target') or '')
                     for d in node['deps'] for k in d['dep_kinds'] if k['kind']!='dev')
        safe.append((identities[current],sorted(contexts.get(current,())),features,edges))
    canonical=json.dumps(sorted(safe),separators=(',',':'),ensure_ascii=True).encode('ascii')
    return digest(canonical),sorted(identities[k] for k in contexts)


def plan_inputs(project, root, inputs):
    ledger=Ledger()
    for label,body in inputs.items():
        ledger.write((project if label in ('Cargo.toml','Cargo.lock') else root)/label,body)
    ledger.write(project/'src/main.rs',b'compile_error!("offline metadata proof only");\n')
    ledger.write(project/'build.rs',b'compile_error!("do not run build scripts");\n')
    return ledger


def worker(ppid, cargo_path, rustc_path):
    cargo_started=False
    try:
        risk_env()
        root=Path.cwd()
        need(os.getppid()==ppid and os.getsid(0)==os.getpid() and isolated()
             and os.stat(root).st_uid==os.getuid() and os.stat(root).st_mode&0o077==0,'private supervisor required')
        timer_ready()
        os.umask(0o077)
        resource.setrlimit(resource.RLIMIT_AS,(1536*MIB,)*2)
        resource.setrlimit(resource.RLIMIT_FSIZE,(64*MIB,)*2)
        # Applies to download/unpack before Cargo starts. Parent watches whole worker and Cargo group.
        signal.signal(signal.SIGALRM,signal.SIG_DFL)
        signal.setitimer(signal.ITIMER_REAL,560.0)
        cargo,rustc=Path(cargo_path),Path(rustc_path)
        binary(cargo,CARGO); binary(rustc,RUSTC)
        inv=module(content(root/'archive_parser.py',128*1024),PARSER,'_candidate_archive_parser')
        http=module(content(root/'official_transport.py',128*1024),VERIFIER,'_candidate_official_transport')
        project=root/'project'
        locked=inv.lock_data(project/'Cargo.lock',project/'Cargo.toml')
        identities=http.identities(content(project/'Cargo.lock',MIB))
        ledger=Ledger(); ledger.bill(sum(p.stat().st_size for p in (root/'archive_parser.py',root/'official_transport.py',
                         project/'Cargo.lock',project/'Cargo.toml',project/'src/main.rs',project/'build.rs')))
        archives,vendor,home=(root/n for n in ('archives','vendor','metadata-home'))
        for p in (archives,vendor,home): p.mkdir(mode=0o700)
        no_config(project,home/'cargo-home')
        total=0
        start=time.monotonic()
        retained=[]
        for crate in identities:
            path,size=retain(http,crate,archives,ledger,min(http.MAX_ARCHIVE,http.MAX_TOTAL-total),start+http.JOB_SECONDS)
            total+=size
            retained.append((crate,path))
        manifest_digests={(crate.name,crate.version):materialize(inv,content(path,http.MAX_ARCHIVE),crate,vendor,ledger)
                          for crate,path in retained}
        need(set(manifest_digests)==set(locked),'materialized manifest count differs from approved lock')
        verify_vendor_manifests(vendor,manifest_digests)
        # No archive or package code executes. Exact trusted targets remain inert.
        inv.lock_data(project/'Cargo.lock',project/'Cargo.toml')
        signal.setitimer(signal.ITIMER_REAL,0)
        cargo_started=True
        data=metadata(cargo,rustc,project,vendor,home,time.monotonic()+110,managed=True)
        inv.lock_data(project/'Cargo.lock',project/'Cargo.toml')
        verify_vendor_manifests(vendor,manifest_digests)
        graph,selected=graph_receipt(inv,data,locked,project,vendor,manifest_digests)
        safe={'result':'PASS','scope':'candidate-metadata-not-kernel-isolation','target':inv.TARGET,
              'lock_sha256':inv.LOCK_SHA,'manifest_sha256':inv.MANIFEST_SHA,'archives':len(retained),
              'compressed_bytes':total,'expanded_bytes':ledger.expanded,'logical_app_bytes':ledger.written,
              'header_reads':ledger.header_reads,'materialized_members':ledger.members,
              'selected_ids':selected,'graph_sha256':graph,'graph_projection':PROJECTION,'kernel_quota':'NOT_RUN','kernel_egress':'NOT_RUN',
              'canonical_graph_equivalence':'NOT_RUN','native_build':'NOT_RUN','sbom_redistribution':'NOT_RUN'}
        output(safe)
        return 0
    except Exception:
        if cargo_started:
            # A failed post-metadata check also invalidates that session; retire it before exiting.
            os.killpg(os.getpgrp(),signal.SIGKILL)
        output({'result':'FAIL','reason':'candidate integrity, capacity, transport or metadata check did not pass'})
        return 1


def isolated():
    return bool(sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode)


def output(record):
    import json
    body=(json.dumps(record,sort_keys=True,ensure_ascii=True,separators=(',',':'))+'\n').encode('ascii')
    need(len(body)<=RECEIPT_CAP,'candidate receipt cap')
    sys.stdout.buffer.write(body)


class RedactedParser(argparse.ArgumentParser):
    def error(self,message):
        raise Rejected('unsupported candidate arguments')


def main(argv):
    import json
    ap=RedactedParser(description=__doc__,allow_abbrev=False)
    for key in ('lock','manifest','official-verifier','archive-parser','cargo','rustc','scratch'):
        ap.add_argument('--'+key,required=True,type=Path)
    try:
        args=ap.parse_args(argv)
        risk_env()
        timer_ready()
        need(isolated() and args.scratch.is_dir() and not args.scratch.is_symlink(),'approved isolated runner required')
        parts={'official_transport.py':content(args.official_verifier,128*1024),
               'archive_parser.py':content(args.archive_parser,128*1024),
               'Cargo.lock':content(args.lock,MIB),'Cargo.toml':content(args.manifest,64*1024)}
        http=module(parts['official_transport.py'],VERIFIER,'_parent_official_transport')
        need(digest(parts['archive_parser.py'])==PARSER and digest(parts['Cargo.toml'])==MANIFEST,'input pin mismatch')
        locked=http.identities(parts['Cargo.lock']); allowed={f'{p.name}@{p.version}' for p in locked}
        binary(args.cargo,CARGO); binary(args.rustc,RUSTC)
        with cancellation() as state, tempfile.TemporaryDirectory(prefix='comgu-candidate-',dir=args.scratch.resolve()) as directory:
            root=Path(directory)
            plan_inputs(root/'project',root,parts)
            with (root/'receipt.json').open('x+b') as result:
                command=[sys.executable,'-I','-B','-S','-c',BOOTSTRAP,str(Path(__file__).resolve()),
                         str(os.getpid()),str(args.cargo),str(args.rustc)]
                status=wait_worker(command,root,{'HOME':str(root),'TMPDIR':str(root),'LANG':'C'},result,WALL,state)
                result.seek(0)
                raw=result.read(RECEIPT_CAP+1)
            need(status==0 and 0<len(raw)<=RECEIPT_CAP,'candidate worker failed or was interrupted')
            safe=validate_candidate(json.loads(raw,object_pairs_hook=http.unique_fields),http,allowed)
            state.check()
            output(safe)
            return 0
    except Cancelled:
        output({'result':'FAIL','reason':'candidate verification interrupted; no evidence'})
    except Rejected as error:
        output({'result':'FAIL','reason':str(error)})
    except (Exception,KeyboardInterrupt):
        output({'result':'FAIL','reason':'candidate input, subprocess or evidence could not be verified'})
    return 1


def validate_candidate(safe,http,allowed):
    import re
    fixed={'result':'PASS','scope':'candidate-metadata-not-kernel-isolation','target':'x86_64-unknown-linux-gnu',
           'lock_sha256':http.LOCK_SHA,'manifest_sha256':MANIFEST,'archives':len(allowed),'kernel_quota':'NOT_RUN',
           'kernel_egress':'NOT_RUN','graph_projection':PROJECTION,'canonical_graph_equivalence':'NOT_RUN','native_build':'NOT_RUN',
           'sbom_redistribution':'NOT_RUN'}
    counts={'compressed_bytes':http.MAX_TOTAL,'expanded_bytes':EXPANDED,'logical_app_bytes':APP_CAP,
            'header_reads':HEADERS,'materialized_members':MEMBERS}
    need(isinstance(safe,dict) and set(safe)==set(fixed)|set(counts)|{'graph_sha256','selected_ids'}
         and all(safe[k]==v for k,v in fixed.items()) and type(safe['archives']) is int
         and all(type(safe[k]) is int and 0<safe[k]<=v for k,v in counts.items())
         and safe['compressed_bytes']<=safe['logical_app_bytes'],'invalid candidate receipt')
    ids=safe['selected_ids']
    need(isinstance(ids,list) and bool(ids) and all(isinstance(i,str) and i in allowed for i in ids)
         and ids==sorted(set(ids)) and isinstance(safe['graph_sha256'],str)
         and re.fullmatch(r'[a-f0-9]{64}',safe['graph_sha256']),'invalid candidate graph receipt')
    return safe


if __name__=='__main__':
    raise SystemExit(main(sys.argv[1:]))
