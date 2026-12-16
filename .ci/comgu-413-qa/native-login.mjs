// One-shot, official CLI and protected LocalAPI on disposable approved Windows QA only.
import { spawnSync } from 'node:child_process';
import { request } from 'node:http';
import { statSync, readFileSync, realpathSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { isAbsolute, join } from 'node:path';
import { performance } from 'node:perf_hooks';
import { setTimeout as delay } from 'node:timers/promises';

const e=process.env, origin=process.argv[2]??'';
const pipe='\\\\.\\pipe\\ProtectedPrefix\\Administrators\\Tailscale\\tailscaled';
const allowed=new Set(['NeedsLogin','NoState','NeedsMachineAuth','InUseOtherUser','Running','Starting','Stopped']);
const telemetryNames=new Set(['no-node','wrong-node','registered-no-map','mapped-no-relay','relay-bound']);
const transient=new Set(['ENOENT','ECONNREFUSED','ECONNRESET','EPIPE','EBUSY','ETIMEDOUT']);
const expected='comgu-native-fixture.comgu-fixture-invalid.ts.net.';
const root=e.ProgramW6432||e.ProgramFiles||'';
const limit=96*1024;
const emit=p=>console.log('Native login gate: '+p);
const fail=p=>{emit(p);throw Error('fixture stop');};
const admit=()=>process.platform==='win32' && ['x64','arm64'].includes(process.arch) && e.RUNNER_ARCH===process.arch.toUpperCase() &&
	e.GITHUB_ACTIONS==='true' && e.RUNNER_ENVIRONMENT==='github-hosted' && e.GITHUB_REPOSITORY==='Tanaboonnnnn/Com-gu' &&
	e.GITHUB_REPOSITORY_ID==='1350683466' && e.GITHUB_ACTOR==='Tanaboonnnnn' && e.GITHUB_TRIGGERING_ACTOR==='Tanaboonnnnn' &&
	e.GITHUB_REF==='refs/heads/candidate/gemini-activity-v4.1.3-qa' && e.GITHUB_EVENT_NAME==='push' && e.GITHUB_RUN_ATTEMPT==='1' &&
	/^S-1-5-21-(\d+-){3}\d+$/.test(e.COMGU_QA_SID??'') && /^[a-f0-9]{40}$/.test(e.COMGU_STAGE_413_SOURCE_SHA??'') &&
	isAbsolute(root) && process.argv.length===3 && /^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}$/.test(origin);

function get(target,path) {
	return new Promise(resolve=>{
		let done=false,timer,q;
		const finish=v=>{if(!done){done=true;clearTimeout(timer);resolve(v);}};
		try {
			q=request({...target,path,method:'GET',agent:false,headers:{Accept:'application/json, text/plain'}},r=>{
				let n=0;const chunks=[];
				r.on('data',b=>{n+=b.length;if(n>limit){finish({error:'invalid'});q.destroy();}else chunks.push(b);});
				r.on('error',()=>finish({error:'invalid'}));
				r.on('end',()=>finish(r.complete ? {code:r.statusCode,body:Buffer.concat(chunks).toString('utf8')} : {error:'invalid'}));
			});
			q.on('error',err=>finish({error:transient.has(err?.code)?err.code:'denied'}));
			timer=setTimeout(()=>{finish({error:'ETIMEDOUT'});q.destroy();},1800);
			q.end();
		} catch{finish({error:'denied'});}
	});
}
const pipeGet=p=>get({socketPath:pipe,host:'local-tailscaled.sock'},p);
const status=()=>pipeGet('/localapi/v0/status?peers=false');
const telemetry=async(port)=>{
	const t=await get({hostname:'127.0.0.1',port},'/fixture-phase');
	return t.code===200 && telemetryNames.has(t.body)?t.body:'invalid';
};
const parse=r=>{
	if(r.code!==200)return null;
	let p;
	try{p=JSON.parse(r.body);}catch{return null;}
	if(!p || !allowed.has(p.BackendState) || (p.HaveNodeKey!==undefined && typeof p.HaveNodeKey!=='boolean') ||
		(p.Self!==null && typeof p.Self!=='object'))return null;
	return {state:p.BackendState,hasKey:p.HaveNodeKey===true,dns:p.Self?.DNSName,
		auth:typeof p.AuthURL==='string' && !!p.AuthURL,online:p.Self?.Online===true};
};
// Diagnostic comparison only after the real direct status read is denied. Never a fallback.
function compareStockStatus() {
	const expected=join(root,'Tailscale','tailscale.exe'), path=e.COMGU_QA_STOCK_STATUS_CLI??'';
	const sha=e.COMGU_QA_STOCK_STATUS_SHA256??'', maxExe=128*1024*1024, maxOut=64*1024;
	if(!isAbsolute(path)||path.toLowerCase()!==expected.toLowerCase()||!/^([a-f0-9]{64})$/.test(sha))
		return 'stock-status-unverified-binary';
	try {
		const file=statSync(path);
		if(!file.isFile()||file.size<1||file.size>maxExe||realpathSync(path).toLowerCase()!==expected.toLowerCase())
			return 'stock-status-unverified-binary';
		const bytes=readFileSync(path);
		if(bytes.length!==file.size||createHash('sha256').update(bytes).digest('hex')!==sha)
			return 'stock-status-unverified-binary';
	} catch { return 'stock-status-unverified-binary'; }
	let probe;
	try {
		probe=spawnSync(path,['status','--json','--peers=false'],{
			shell:false,windowsHide:true,timeout:7000,maxBuffer:maxOut,stdio:['ignore','pipe','pipe'],
		});
	} catch { return 'stock-status-launch-failed'; }
	if(!probe) return 'stock-status-launch-failed';
	if(probe.error?.code==='ETIMEDOUT') return 'stock-status-timeout';
	if(probe.error?.code==='ENOBUFS'||(probe.stdout?.length??0)>maxOut||(probe.stderr?.length??0)>maxOut)
		return 'stock-status-output-limit';
	if(probe.error) return 'stock-status-launch-failed';
	if(probe.signal||probe.status!==0) return 'stock-status-read-denied-or-failed';
	if(probe.stderr?.length) return 'stock-status-unexpected-stderr';
	const state=parse({code:200,body:probe.stdout?.toString('utf8')??''});
	if(!state) return 'stock-status-invalid';
	return state.state==='NeedsLogin'&&!state.hasKey&&!state.auth&&!state.dns&&!state.online ?
		'stock-status-readable-clean' : 'stock-status-readable-other';
}
function rejectDirectStatus(code) {
	emit(code===401?'status-http-401':'status-http-403');
	emit(compareStockStatus());
	fail('direct-status-refused');
}
async function ready() {
	const end=performance.now()+24000;
	let announced=false,last='pipe-deadline';
	while(performance.now()<end) {
		const r=await pipeGet('/server-status');
		if(transient.has(r.error)){last='pipe-deadline';await delay(250);continue;}
		if(r.code===503){last='backend-deadline';await delay(250);continue;}
		if(r.code!==200)fail(r.error?'pipe-denied':'server-unexpected');
		if(!announced){emit('backend-ready');announced=true;}
		const q=await status();
		if(transient.has(q.error)){last='pipe-deadline';await delay(250);continue;}
		if([401,403].includes(q.code))rejectDirectStatus(q.code);
		const s=parse(q);if(!s)fail('status-invalid');
		if(s.hasKey || s.auth || s.dns || s.state==='InUseOtherUser')fail('not-a-clean-profile');
		if(s.state==='NoState'){last='backend-deadline';await delay(250);continue;}
		if(s.state!=='NeedsLogin')fail('profile-unexpected');
		emit('ordinary-login-required');return;
	}
	fail(last);
}
function statusClass(s){
	return !s?'post-unavailable':s.auth?'post-interactive-auth':s.state==='Running'?'post-running':
		s.state==='Starting'?'post-starting':s.state==='NeedsLogin'?'post-needs-login':'post-other-state';
}
async function main(){
	if(!admit())fail('admission-refused');
	const u=new URL(origin);
	if(u.origin!==origin||u.hostname!=='127.0.0.1'||!u.port||Number(u.port)>65535)fail('admission-refused');
	const port=Number(u.port);
	if(await telemetry(port)!=='no-node')fail('controller-not-clean');
	await ready();
	emit('cli-starting');
	let cli;
	try {
		cli=spawnSync(join(root,'Tailscale','tailscale.exe'),[
			'up','--login-server='+origin,'--hostname=comgu-native-fixture','--accept-dns=false','--accept-routes=false',
			'--unattended','--timeout=35s'
		],{shell:false,windowsHide:true,timeout:44000,maxBuffer:limit,stdio:['ignore','pipe','pipe']});
	}catch{fail('cli-launch-failed');}
	if(cli.error && cli.error.code!=='ETIMEDOUT')fail(cli.error.code==='ENOBUFS'?'cli-output-limit':'cli-launch-failed');
	if(cli.status!==0||cli.error||cli.signal){
		const privateError=Buffer.from(cli.stderr??[]).toString('utf8',0,4096);
		emit(cli.error?.code==='ETIMEDOUT'||/(?:timed out|context deadline exceeded)/i.test(privateError)?'cli-timeout':
			/(?:another user|in use|running in server mode|access is denied)/i.test(privateError)?'cli-permission':
			/(?:all non-default settings|without --force-reauth)/i.test(privateError)?'cli-preferences':'cli-nonzero');
		emit('telemetry-'+await telemetry(port));
		fail(statusClass(parse(await status())));
	}
	emit('cli-succeeded');
	const end=performance.now()+8500;
	let stage='invalid',why='post-unavailable';
	while(performance.now()<end){
		stage=await telemetry(port);
		if(stage==='wrong-node')fail('telemetry-wrong-node');
		const q=await status(),s=parse(q);
		if([401,403].includes(q.code))rejectDirectStatus(q.code);
		if(s?.auth)fail('post-interactive-auth');
		if(s?.dns && s.dns!==expected)fail('post-dns-mismatch');
		if(s?.state==='Running'&&s.hasKey&&s.online&&s.dns===expected&&stage==='relay-bound'){
			emit('telemetry-relay-bound');emit('owned-running-dns');return;
		}
		why=statusClass(s);await delay(270);
	}
	emit('telemetry-'+stage);fail(why);
}
try {emit('module-entered');await main();}catch(e){if(e?.message!=='fixture stop')emit('probe-error');process.exitCode=1;}
