/** Fixed project tasks only. Shares the native OS-confining ComGu executor, not
 * the numeric and interactive terminal session API. No raw child handle or
 * output is ever returned to a remote caller. */
import { spawn, type ChildProcess } from 'node:child_process';
import { accessSync, constants, existsSync, promises as fs, statSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { requireCommandSandbox, spawnSandboxedCommand } from './run/command-sandbox.js';
import { terminateProcessTree } from './exec.js';

export type GeminiProjectTask = 'test'|'build'|'typecheck';
export type GeminiJobScope = Readonly<{principal:string; grantId:string}>;
export interface GeminiProjectTaskInput {
  /** Trusted canonical root of the selected, currently granted Node project. Never model-supplied. */
  root: string;
  task: GeminiProjectTask;
  scope: GeminiJobScope;
  signal: AbortSignal;
  authorize: (scope: GeminiJobScope) => boolean | Promise<boolean>;
  /** Emits fixed progress messages only; raw project output may contain credentials. */
  onOutput?: (message:string)=>void;
}
type Result = {exitCode:number|null; cancelled?:true};
const tasks=new Set<GeminiProjectTask>(['test','build','typecheck']);
const deny=():never=>{throw new Error('PROJECT_TASK_DENIED');};
function checkScope(s:GeminiJobScope){
  return !!s && [s.principal,s.grantId].every(v=>typeof v==='string'&&v.length>0&&v.length<=1024&&!/[\u0000-\u001f\u007f]/.test(v));
}
async function checkProject(root:string) {
  if(typeof root!=='string'||!path.isAbsolute(root)||root===path.parse(root).root||await fs.realpath(root)!==root)deny();
  const manifest=path.join(root,'package.json');
  if(!(await fs.lstat(manifest)).isFile() || await fs.realpath(manifest)!==manifest)deny();
}
function systemPath(value:string|undefined) {
  if(!value||!/^[A-Za-z]:\\/.test(value)||/[";\u0000-\u001f]/.test(value)||path.win32.normalize(value)!==value){
    throw new Error('PROJECT_TASK_WINDOWS_BOOTSTRAP_UNAVAILABLE');
  }
  return value as string;
}
function linuxExecutable(name:string) {
  const dirs=['/usr/local/bin','/usr/bin','/bin','/snap/bin',...(process.env.PATH??'').split(':').filter(Boolean)];
  for(const dir of dirs){
    const candidate=path.join(dir,name);
    try{
      if(existsSync(candidate)&&statSync(candidate).isFile()){accessSync(candidate,constants.X_OK);return candidate;}
    }catch{/* keep looking */}
  }
  throw new Error('PROJECT_TASK_LINUX_BOOTSTRAP_UNAVAILABLE');
}
function fixedCommand(task:GeminiProjectTask,platform:NodeJS.Platform=process.platform) {
  if(platform!=='win32'){
    // System-installed Node/npm only; the project and request never choose the runtime.
    const npm=linuxExecutable('npm'),node=linuxExecutable('node');
    const dirs=[path.dirname(node),path.dirname(npm),'/usr/bin','/bin'].filter((value,index,all)=>all.indexOf(value)===index);
    const env:NodeJS.ProcessEnv={
      PATH:dirs.join(':'),HOME:os.homedir(),CI:'1',
      NPM_CONFIG_USERCONFIG:'/dev/null',NPM_CONFIG_UPDATE_NOTIFIER:'false',
      NPM_CONFIG_CACHE:path.join(os.tmpdir(),'comgu-npm-cache')
    };
    return {command:[npm,'--offline','--no-audit','--no-fund','--ignore-scripts','--logs-max=0','--prefix','.','run',task],env};
  }
  // Only administrator-installed Windows PowerShell/Node are eligible. Their
  // locations and env come from the service process, never from the project or
  // request. No shell startup/profile, execution policy override, or host PATH.
  const windows=systemPath(process.env.SystemRoot);
  const programs=systemPath(process.env.ProgramFiles);
  // CreateProcessW needs the OS's actual AppContainer profile location when
  // MXC is supplied an explicit environment (otherwise Win32 error 203).
  // This is a path string, not a granted path: filesystem scope stays [root].
  const localAppData=systemPath(process.env.LOCALAPPDATA);
  const system32=path.win32.join(windows,'System32');
  const powershell=path.win32.join(system32,'WindowsPowerShell','v1.0','powershell.exe');
  const cmd=path.win32.join(system32,'cmd.exe');
  const runtimeSource=path.win32.join(programs,'nodejs');
  const env:NodeJS.ProcessEnv={
    SystemRoot:windows, WINDIR:windows, SystemDrive:path.win32.parse(windows).root.slice(0,2), LOCALAPPDATA:localAppData,
    ComSpec:cmd, Path:[runtimeSource,system32,windows].join(';'), PATHEXT:'.COM;.EXE;.BAT;.CMD',
    CI:'1', NPM_CONFIG_USERCONFIG:'NUL', NPM_CONFIG_UPDATE_NOTIFIER:'false'
  };
  // runtimePolicy prepends *only* the verified read-only mirror. If absent,
  // our first path is Program Files/nodejs and the job fails rather than
  // resolving node/npm relative to the project or accepting another runtime.
  const script=[
    "$ErrorActionPreference='Stop'",
    "$r=($env:Path -split ';')[0]",
    "if ($r -notmatch '^[A-Za-z]:\\\\ComGuRuntime-[a-f0-9]{16}$') { exit 125 }",
    "& ([IO.Path]::Combine($r,'node.exe')) ([IO.Path]::Combine($r,'node_modules','npm','bin','npm-cli.js'))"+
      " --offline --no-audit --no-fund --ignore-scripts --logs-max=0 --prefix . run "+task,
    'exit $LASTEXITCODE'
  ].join('; ');
  return {nodeRuntimeDirectory:runtimeSource,command:[powershell,'-NoLogo','-NoProfile','-NonInteractive','-Command',script],env};
}

export async function runGeminiProjectTask(input:GeminiProjectTaskInput,platform:NodeJS.Platform=process.platform):Promise<Result> {
  const {root,task,signal,authorize,onOutput}=input;
  if(!tasks.has(task)||!checkScope(input.scope)||typeof authorize!=='function'||!signal)deny();
  const scope=Object.freeze({principal:input.scope.principal,grantId:input.scope.grantId});
  async function requireGrant(){
    if(signal.aborted)deny();
    let ok=false;
    try{ok=await authorize(scope)===true;}catch{ /* no positive proof */ }
    if(!ok||signal.aborted)deny();
  }
  await requireGrant();
  await checkProject(root);
  const roots=Object.freeze([root]);
  if(platform==='win32') requireCommandSandbox({roots,cwd:root}); // No environment preparation or local spawn on unsupported hosts.
  const fixed=fixedCommand(task,platform);
  async function revalidate(){
    await checkProject(root);
    await requireGrant();
  }
  await revalidate();
  let child:ChildProcess;
  if(platform==='win32'){
    const launch=await spawnSandboxedCommand({...fixed,roots,cwd:root,tty:false,revalidate});
    if(launch.kind!=='child'){
      // A PTY violates the noninteractive contract. Retire the unexpected private handle.
      try{launch.process.kill();}catch{ /* no success evidence */ }
      throw new Error('PROJECT_TASK_INVALID_NATIVE_HANDLE');
    }
    child=launch.process;
  }else{
    await revalidate();
    child=spawn(fixed.command[0]!,fixed.command.slice(1),{
      cwd:root,env:fixed.env,stdio:['pipe','pipe','pipe'],shell:false,detached:true,windowsHide:true
    });
  }
  return await new Promise<Result>((resolve,reject)=>{
    let stopped=false,terminating=false,finished=false,checking=false,reported=false;
    let watch:ReturnType<typeof setInterval>|undefined;
    const cleanup=()=>{
      finished=true;clearInterval(watch);signal.removeEventListener('abort',stop);
      child.off('error',error);child.off('exit',exit);child.off('close',exit);child.off('spawn',maybeTerminate);
      child.stdout?.off('data',drain);child.stderr?.off('data',drain);
      child.stdout?.off('error',ignore);child.stderr?.off('error',ignore);
    };
    const ignore=()=>{};
    // Drain pipes, but do not try to redact arbitrary raw or split credentials.
    const drain=()=>{
      if(!finished&&!stopped&&!signal.aborted&&!reported){
        reported=true;
        try{onOutput?.('Project task produced output (contents withheld).');}catch{ /* telemetry never authorizes anything */ }
      }
    };
    function maybeTerminate(){
      if(!stopped||terminating||finished||!child.pid||child.exitCode!=null||child.signalCode!=null)return;
      terminating=true;
      // The return of a tree-kill helper is NOT evidence that the process exited.
      void terminateProcessTree(child.pid,true).catch(ignore);
    }
    function stop(){stopped=true;maybeTerminate();}
    function exit(code:number|null, nativeSignal:NodeJS.Signals|null){
      if(finished)return;
      cleanup();
      const exitCode=Number.isSafeInteger(code)?code:null;
      if(terminating && exitCode===null && (nativeSignal==='SIGKILL'||nativeSignal==='SIGTERM')){
        // A numeric status alone can be a natural failure, including on Windows.
        // Only accept the actual native termination signal after a stop request.
        resolve({exitCode:null,cancelled:true});
      }else resolve({exitCode});
    }
    function error(){
      if(finished)return;
      if(child.pid){stop();return;}
      cleanup();reject(new Error('PROJECT_TASK_NATIVE_LAUNCH_FAILED'));
    }
    async function validateLive(){
      if(checking||finished||stopped)return;
      checking=true;
      try{await revalidate();}catch{if(!finished)stop();}finally{checking=false;}
    }
    child.once('error',error);child.once('exit',exit);child.once('close',exit);child.once('spawn',maybeTerminate);
    child.stdout?.on('error',ignore);child.stderr?.on('error',ignore);
    child.stdout?.on('data',drain);child.stderr?.on('data',drain);
    signal.addEventListener('abort',stop,{once:true});
    if(signal.aborted)stop();
    if(child.exitCode!=null||child.signalCode!=null){exit(child.exitCode,child.signalCode);return;}
    // Real exit may precede the async MXC handle delivery, so use native
    // evidence above; otherwise a live timer checks grants even on silent jobs.
    watch=setInterval(()=>{void validateLive();},1000); watch.unref?.();
    void validateLive(); child.stdin?.on('error',ignore); child.stdin?.end();
  });
}
