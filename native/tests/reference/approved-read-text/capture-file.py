import json,os,pathlib,shutil,subprocess,tarfile,tempfile,sys
HERE=pathlib.Path(__file__).resolve().parent
root,dep=map(lambda p:pathlib.Path(p).resolve(),sys.argv[1:])
ref='11bcbf23d30b2332483e78bbcd29b3be6cebdbb6'
def git(*args):return subprocess.check_output(['git','-C',root,*args])
lock=git('show',ref+':package-lock.json')
if lock!=(dep/'package-lock.json').read_bytes():
    raise SystemExit('dependency lock mismatch')
for pkg in ['vitest','@modelcontextprotocol/server','@modelcontextprotocol/core','@modelcontextprotocol/node']:
    expected=json.loads(lock)['packages']['node_modules/'+pkg]['version']
    if json.loads((dep/'node_modules'/pkg/'package.json').read_text())['version']!=expected:raise SystemExit('installed version mismatch: '+pkg)
with tempfile.TemporaryDirectory(dir=HERE,prefix='.readonly-') as td:
    work=pathlib.Path(td)
    tree=work/'tree'; tree.mkdir()
    home=work/'home'; home.mkdir()
    archive=work/'ref.tar'
    archive.write_bytes(git('archive',ref,'src','packages','extras/gemini-preview','test/loopback-fetch.ts','vitest.config.ts','tsconfig.json','package.json'))
    with tarfile.open(archive) as t:t.extractall(tree,filter='data')
    packages=tree/'node_modules';packages.mkdir()
    for item in (dep/'node_modules').iterdir():
        if not item.name.startswith('.'): (packages/item.name).symlink_to(item,target_is_directory=item.is_dir())
    shutil.copyfile(HERE/'reference-file.test.ts',tree/'test'/'reference-file.test.ts')
    shutil.copyfile(HERE/'fixture-bytes.json',tree/'test'/'fixture-bytes.json')
    destination=work/'observed.json'
    env={'PATH':os.defpath+os.pathsep+str(pathlib.Path(shutil.which('node')).parent),'HOME':str(home),'TMPDIR':str(home),'XDG_CONFIG_HOME':str(home),'XDG_CACHE_HOME':str(home),'XDG_DATA_HOME':str(home),'ORACLE_OBSERVATIONS':str(destination),'CI':'1','NO_COLOR':'1','COMGU_TEST_LOCAL_FETCH':'1'}
    subprocess.run(['node',str(dep/'node_modules/vitest/vitest.mjs'),'run','--maxWorkers=1','test/reference-file.test.ts'],cwd=tree,env=env,stdout=sys.stderr,check=True,timeout=80)
    print(destination.read_text(),end='')
