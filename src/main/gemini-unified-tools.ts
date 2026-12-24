import { createHash, randomUUID } from 'node:crypto';
import { createGeminiDesktopTools, type GeminiDesktopGrant } from './gemini-desktop-tools.js';
import type { DesktopDriver } from './desktop/driver.js';
import type { Root } from '../shared/types.js';
// @ts-expect-error JavaScript journal also runs in the standalone Node test suite.
import { createJobRegistry } from '../../extras/gemini-preview/job-registry.mjs';

type Auth = { principal: string; stillAuthorized(): Promise<boolean> };
type Scope = { principal: string; grantId: string };
type Task = 'test' | 'build' | 'typecheck';
const tasks = ['test','build','typecheck'] as const;
type Runner = (p: {root:string; task:Task; scope:Scope; signal:AbortSignal;
  authorize(scope:Scope):Promise<boolean>; onOutput(chunk:string):void}) => Promise<{exitCode:number|null;cancelled?:true}>;
type Consent = {kind:'project'; root:string; task:Task} |
  {kind:'desktop'; windowId:number; title:string; process:string};
interface Options {
  driver(): DesktopDriver;
  confirm(value:Consent, signal?:AbortSignal): Promise<boolean>;
  workspaceNames: readonly string[];
  workspaceKey: string;
  workspace(name: string|undefined): Promise<Root>;
  capability(name: 'job'|'observe'|'computer'): boolean;
  journal: string;
  writable(): boolean;
  principalCurrent(principal:string): boolean;
  runner: Runner;
}

const names = new Set(['observe','computer','run_project_task','job_status','job_logs','cancel_job']);
const jobNames = ['run_project_task','job_status','job_logs','cancel_job'] as const;
const result = (data:unknown) => ({isError:false,content:[{type:'text' as const,text:JSON.stringify(data)}]});
const fail = (message:string) => ({isError:true,content:[{type:'text' as const,text:message}]});
const digest = (input:unknown) => createHash('sha256').update(JSON.stringify(input)).digest('hex');
const id = {type:'string',format:'uuid'};
const request = {type:'string',minLength:8,maxLength:128,pattern:'^[A-Za-z0-9_.:-]+$'};
const idPattern = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const scopeFields: Record<string,Record<string,unknown>> = {
  run_project_task:{task:{type:'string',enum:tasks},request_id:request},
  job_status:{job_id:id},job_logs:{job_id:id,cursor:{type:'integer',minimum:0}},
  cancel_job:{job_id:id}
};
const descriptions: Record<string,string> = {
  run_project_task:'Queue a locally approved Node project test, build or typecheck in the ComGu Windows sandbox. Use a unique request_id for a new run and reuse it if a reply is lost. Returns a job_id.',
  job_status:'Read an existing project job status and actual exit code without starting a new run.',
  job_logs:'Read a bounded page of available job log events using a cursor. Raw command output is not shared by default.',
  cancel_job:'Ask the native backend to stop a project job. Cancelling is not confirmed cancelled.'
};
function object(x:unknown):x is Record<string,unknown>{
  return x!==null&&typeof x==='object'&&!Array.isArray(x)&&Object.getPrototypeOf(x)===Object.prototype;
}

/** Single Gemini-only scope. Local consent is separate from OAuth, app pairing and GPT permissions. */
export function createGeminiUnifiedTools(options:Options){
  let principal:string|undefined, grant:GeminiDesktopGrant|null=null;
  let generation=0, closed=false, prompting=false, nextConsent=0;
  let desktopConsent:AbortController|undefined;
  let registry:ReturnType<typeof createJobRegistry>|undefined;
  const windowDriver=options.driver;
  const desktop=()=>createGeminiDesktopTools({driver:windowDriver,grant:()=>!closed&&options.writable()&&options.capability('observe')&&grant&&options.principalCurrent(grant.principal)?
    {...grant,control:grant.control&&options.capability('computer')}:null});
  let adapter=desktop();
  const ids=new Map(options.workspaceNames.map(name=>[digest([options.workspaceKey,name]),name]));
  const valid=async (auth:Auth)=>!closed&&auth.principal===principal&&options.writable()&&await auth.stillAuthorized();
  const allow=async (s:Scope)=> {
    if(closed||s.principal!==principal||!options.writable()||!options.capability('job')||!await options.principalCurrent(s.principal))return false;
    const workspace=ids.get(s.grantId);
    if(!workspace)return false;
    try{await options.workspace(workspace);return !closed&&s.principal===principal&&options.writable()&&options.capability('job');}
    catch{return false;}
  };
  async function confirm(x:Consent, current:()=>Promise<boolean>, signal?:AbortSignal){
    if(prompting||Date.now()<nextConsent||signal?.aborted||!await current()||prompting)return false;
    const epoch=generation;
    prompting=true;
    try{
      return await options.confirm(x,signal)&&epoch===generation&&!signal?.aborted&&await current();
    }catch{return false;}
    finally{prompting=false;nextConsent=Date.now()+1500;}
  }
  async function ensureDesktop(auth:Auth){
    if(grant&&grant.principal===auth.principal&&grant.expiresAt>Date.now())return true;
    grant=null;
    const epoch=generation;
    const current=async()=>options.capability('observe')&&await valid(auth);
    const {window}=await windowDriver().observe({kind:'active',withIdentity:true});
    if(!window||window.state!=='foreground'||typeof window.identity!=='string'||!window.identity||!Number.isSafeInteger(window.id)||window.id<=0||
        /^(electron|comgu|credentialuibroker|consent)(\.exe)?$/i.test(window.process))return false;
    const consent=new AbortController();
    if(desktopConsent)return false;
    desktopConsent=consent;
    const plain=(v:string,max:number)=>v.replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g,' ').slice(0,max);
    try{
      if(!await confirm({kind:'desktop',windowId:window.id,title:plain(window.title,160),process:plain(window.process,80)},current,consent.signal)
          ||epoch!==generation)return false;
    }finally{if(desktopConsent===consent)desktopConsent=undefined;}
    const issuedAt=Date.now();
    grant={id:randomUUID(),principal:auth.principal,issuedAt,expiresAt:issuedAt+5*60_000,
      observe:true,control:true,windowId:window.id,windowIdentity:window.identity};
    return true;
  }
  const jobSchemas = jobNames.map(name=>{
    const multi=options.workspaceNames.length>1;
    const properties={...scopeFields[name],...(multi?{workspace:{type:'string',enum:options.workspaceNames}}:{})};
    const write=name==='run_project_task'||name==='cancel_job';
    return {name,description:descriptions[name],inputSchema:{type:'object',properties,
      required:Object.keys(properties).filter(k=>k!=='cursor'),additionalProperties:false},
      annotations:{readOnlyHint:!write,destructiveHint:write,idempotentHint:!write}};
  });
  const getRegistry=()=>registry??=(createJobRegistry({
    file:options.journal,authorize:allow,
    redact:(message:string)=>message==='Project task produced output (contents withheld).'?message:'[output withheld]',
    async approve({scope,spec,signal}:{scope:Scope;spec:{task:Task};signal:AbortSignal}){
      const workspace=ids.get(scope.grantId);
      if(!workspace||!tasks.includes(spec.task)||!await allow(scope))return false;
      const root=await options.workspace(workspace);
      return confirm({kind:'project',root:root.name,task:spec.task},()=>allow(scope),signal);
    },
    async run({scope,spec,signal,onOutput}:{scope:Scope;spec:{task:Task};signal:AbortSignal;onOutput(chunk:string):void}){
      const workspace=ids.get(scope.grantId);
      if(!workspace||!tasks.includes(spec.task)||!await allow(scope))throw new Error('JOB_DENIED');
      const root=await options.workspace(workspace);
      return options.runner({root:root.path,task:spec.task,scope,signal,authorize:allow,onOutput});
    }
  }));
  function revoke(){
    generation++;
    desktopConsent?.abort();
    desktopConsent=undefined;
    principal=undefined;
    grant=null;
    adapter.invalidate();
    adapter=desktop();
  }
  return {
    async listTools(){
      if(closed||!options.writable())return [];
      const editable=options.capability('job')?(await Promise.all(options.workspaceNames.map(async name=>{
        try{await options.workspace(name);return name;}catch{return null;}
      }))).filter((name):name is string=>name!==null):[];
      if(closed||!options.writable())return [];
      const visible=adapter.listTools().filter(tool=>options.capability('observe')&&
        (tool.name==='observe'||options.capability('computer')));
      const jobs=editable.length&&options.capability('job')?structuredClone(jobSchemas):[];
      for(const tool of jobs){
        if(options.workspaceNames.length>1)tool.inputSchema.properties.workspace={type:'string',enum:editable};
      }
      return [...visible,...jobs];
    },
    async callTool(name:string,args:unknown,auth:Auth){
      if(closed||!names.has(name)||!object(args)||!await auth.stillAuthorized())return fail('CAPABILITY_DENIED');
      if(principal!==auth.principal){revoke();principal=auth.principal;}
      if(!await valid(auth))return fail('CAPABILITY_DENIED');
      if(name==='observe'||name==='computer'){
        if(!options.capability(name))return fail('CAPABILITY_DISABLED: check ComGu’s Desktop permission.');
        if(name==='observe'&&Object.keys(args).length!==0)return fail('INVALID_ARGUMENTS');
        if(name==='observe'&&!await ensureDesktop(auth))return fail('LOCAL_GRANT_REQUIRED: approve the foreground window in ComGu.');
        if(!await valid(auth))return fail('CAPABILITY_DENIED');
        return adapter.callTool(name,args);
      }
      const multi=options.workspaceNames.length>1;
      const fields=scopeFields[name]!;
      if(Object.keys(args).some(key=>!(Object.hasOwn(fields,key)||(multi&&key==='workspace')))||
          (multi&&typeof args.workspace!=='string'))return fail('INVALID_ARGUMENTS');
      const selection=(multi?args.workspace:options.workspaceNames[0]) as string|undefined;
      if(!selection||!options.workspaceNames.includes(selection))return fail('WORKSPACE_REQUIRED');
      const scope={principal:auth.principal,grantId:digest([options.workspaceKey,selection])};
      if(!await allow(scope))return fail('CAPABILITY_DENIED');
      if(name==='run_project_task'){
        if(typeof args.request_id!=='string'||!new RegExp(request.pattern).test(args.request_id)||
            !tasks.includes(args.task as Task))return fail('INVALID_ARGUMENTS');
        return result(await getRegistry().start(scope,{requestId:args.request_id,spec:{task:args.task}}));
      }
      if(typeof args.job_id!=='string'||!idPattern.test(args.job_id))return fail('INVALID_ARGUMENTS');
      if(name==='job_status')return result(await getRegistry().status(scope,args.job_id));
      if(name==='cancel_job')return result(await getRegistry().cancel(scope,args.job_id));
      if(args.cursor!==undefined&&(!Number.isSafeInteger(args.cursor)||(args.cursor as number)<0))return fail('INVALID_ARGUMENTS');
      return result(await getRegistry().logs(scope,args.job_id,args.cursor??0));
    },
    revoke,
    async close(){closed=true;revoke();await registry?.close();}
  };
}
