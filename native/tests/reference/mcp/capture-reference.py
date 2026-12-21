#!/usr/bin/env python3
"""Capture only version-pinned local v4 views. No installation or network fetch."""
import argparse, hashlib, json, os, pathlib, shutil, subprocess, tarfile, tempfile
HERE = pathlib.Path(__file__).resolve().parent
f = json.loads((HERE/'fixture.json').read_text())
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('repo',type=pathlib.Path, help='locally available v4 Git objects')
parser.add_argument('dependency_checkout',type=pathlib.Path, help='trusted install from the same exact package-lock.json')
parser.add_argument('--observe-only',action='store_true',help='output sanitized pinned observations without declaring an oracle match')
a=parser.parse_args()
repo=a.repo.resolve(); dep=a.dependency_checkout.resolve()
def git(*args): return subprocess.check_output(['git','-C',repo,*args])
def run(cmd, cwd, env): return subprocess.check_output(cmd,cwd=cwd,env=env)
def verify_lock():
    pinned=git('show',f['reference']+':package-lock.json')
    if pinned!=(dep/'package-lock.json').read_bytes(): raise SystemExit('dependency lock mismatch')
    lock=json.loads(pinned)
    # Verify the tooling/transport implementations invoked rather than infer installed versions from the lockfile alone.
    for pkg in ['vitest','vite','@modelcontextprotocol/server','@modelcontextprotocol/core','@modelcontextprotocol/node','sharp','zod']:
        if json.loads((dep/'node_modules'/pkg/'package.json').read_text())['version']!=lock['packages']['node_modules/'+pkg]['version']:
            raise SystemExit('installed package version mismatch: '+pkg)
verify_lock()
# All mutable resources live inside this new owned temporary tree and disappear on exit.
with tempfile.TemporaryDirectory(dir=HERE,prefix='.oracle-scratch-') as td:
    scratch=pathlib.Path(td); tree=scratch/'ref'; tree.mkdir()
    isolated=scratch/'profile';isolated.mkdir()
    packages=tree/'node_modules';packages.mkdir()
    for pkg in (dep/'node_modules').iterdir():
        if not pkg.name.startswith('.'): (packages/pkg.name).symlink_to(pkg,target_is_directory=pkg.is_dir())
    # Selected pinned source only; no old profiles, working tree state, .git, credentials or user documents.
    tar=scratch/'src.tar'
    tar.write_bytes(git('archive','--format=tar',f['reference'],'package.json','tsconfig.json','vitest.config.ts','src','packages','extras/gemini-preview','test/loopback-fetch.ts','test/gemini-zrok-setup.test.ts'))
    with tarfile.open(tar) as t:t.extractall(tree,filter='data')
    testdir=tree/'test'
    for src,dest in [('core-reference.test.ts','oracle-core.test.ts'),('fixture.json','fixture.json'),('wire.mjs','wire.mjs')]:shutil.copyfile(HERE/src,testdir/dest)
    capture=scratch/'core-observations.json'
    env={'PATH':os.defpath+os.pathsep+str(pathlib.Path(shutil.which('node')).parent),'HOME':str(isolated),'TMPDIR':str(isolated),'XDG_CONFIG_HOME':str(isolated),'XDG_CACHE_HOME':str(isolated),'XDG_DATA_HOME':str(isolated),'ORACLE_OBSERVATIONS':str(capture),'CI':'1','COMGU_TEST_LOCAL_FETCH':'1','NO_COLOR':'1','LC_ALL':'C'}
    cmd=['node',str(dep/'node_modules'/'vitest'/'vitest.mjs'),'run','--maxWorkers=1','test/oracle-core.test.ts']
    subprocess.run(cmd,cwd=tree,env=env,stdout=os.sys.stderr,check=True,timeout=100)
    subprocess.run(['node',str(dep/'node_modules'/'vitest'/'vitest.mjs'),'run','--maxWorkers=1','test/gemini-zrok-setup.test.ts','-t','restores the exact verified and paired zrok route|does not restore a legacy record with ambiguous Stop history|does not restore when the selected folder grant was revoked or changed'],cwd=tree,env=env,stdout=os.sys.stderr,check=True,timeout=80)
    probe="import assert from 'node:assert/strict'; await assert.rejects(Promise.resolve().then(()=>fetch('data:text/plain,sentinel')),/Non-loopback fetch prohibited in native QA/)"
    subprocess.run(['node','--import','./test/loopback-fetch.ts','--input-type=module','--eval',probe],cwd=tree,env=env,check=True,timeout=10)
    # Provider hostnames in these upstream vectors are inert data. The exercised requests target loopback only.
    subprocess.run(['node','--import','./test/loopback-fetch.ts','--test','--test-name-pattern=shared 443 discovery uses RFC|legacy dedicated desktop routes keep|verified zrok completes confidential PKCE','extras/gemini-preview/path-gateway.test.mjs','extras/gemini-preview/zrok-desktop.test.mjs'],cwd=tree,env=env,stdout=os.sys.stderr,check=True,timeout=80)
    local=json.loads(run(['node','oracle.mjs','reference-partial',str(repo)],HERE,env))
    core=json.loads(capture.read_text());assert not set(core).intersection(local)
    combined=local|core
    capture.write_text(json.dumps(combined))
    if not a.observe_only: subprocess.run(['node','oracle.mjs','compare',str(capture)],cwd=HERE,env=env,stdout=os.sys.stderr,check=True,timeout=10)
    print(json.dumps(combined,indent=2))
