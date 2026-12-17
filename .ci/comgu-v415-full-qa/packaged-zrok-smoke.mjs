// QA-only: real packaged Electron/runtime + packaged gateway, any network only 127.0.0.1.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { access, mkdtemp, readFile, rm } from 'node:fs/promises';
import { request } from 'node:http';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const e=process.env;
const branch='refs/heads/candidate/zrok-v413-windows-x64-qa';
const issuer='https://workspace-ci-fixture.shares.zrok.io';
const other='https://comgu-test.comgu-fixture-invalid.ts.net/comgu';
const host=new URL(issuer).hostname, otherHost=new URL(other).hostname;
const audience=issuer+'/mcp';
const resourceMeta='/.well-known/oauth-protected-resource/mcp';
const asMeta='/.well-known/oauth-authorization-server';
let state='admission', scratch;
const servers=[];
const admit=()=>process.platform==='win32' && ['x64','arm64'].includes(process.arch) &&
	process.arch.toUpperCase()===e.RUNNER_ARCH && e.RUNNER_ENVIRONMENT==='github-hosted' && e.GITHUB_ACTIONS==='true' &&
	e.GITHUB_REPOSITORY==='Tanaboonnnnn/Com-gu' && e.GITHUB_REPOSITORY_ID==='1350683466' && e.GITHUB_ACTOR==='Tanaboonnnnn' &&
	e.GITHUB_TRIGGERING_ACTOR==='Tanaboonnnnn' && e.GITHUB_EVENT_NAME==='push' && e.GITHUB_RUN_ATTEMPT==='1' && e.GITHUB_REF===branch &&
	/^[a-f0-9]{40}$/.test(e.COMGU_V415_BUILD_SHA??'') && path.isAbsolute(e.RUNNER_TEMP??'') &&
	e.COMGU_TEST_LOCAL_FETCH==='1' && e.ELECTRON_RUN_AS_NODE==='1' && !e.ELECTRON_RENDERER_URL &&
	process.argv.length===3 && process.versions.electron && /^ComGu\.exe$/i.test(path.basename(process.execPath));

async function open(a,port=0){
	servers.push(a);const ready=once(a,'listening');a.listen(port,'127.0.0.1');await ready;
	const bound=a.address();assert.equal(bound.address,'127.0.0.1');return bound.port;
}
function web(port,url,{method='GET',authority=host,headers={},body}={}){
	assert.ok(Number.isInteger(port)&&port>0&&port<65536&&url.startsWith('/')&&!url.startsWith('//'));
	return new Promise((resolve,reject)=>{
		const q=request({hostname:'127.0.0.1',port,path:url,method,agent:false,headers:{Host:authority,...headers},signal:AbortSignal.timeout(3000)},r=>{
			let size=0;const chunks=[];
			r.on('data',c=>{size+=c.length;if(size>16384){reject(Error('body cap'));q.destroy();}else chunks.push(c);});
			r.on('error',reject);
			r.on('end',()=>r.complete?resolve({code:r.statusCode,headers:r.headers,body:Buffer.concat(chunks).toString('utf8')}):reject(Error('truncated')));
		});
		q.on('error',reject);q.end(body);
	});
}
async function main(){
	assert.ok(admit());
	const resources=path.join(path.dirname(process.execPath),'resources','gemini-preview');
	assert.equal(path.resolve(process.argv[2]).toLowerCase(),path.resolve(resources).toLowerCase());
	const load=name=>import(pathToFileURL(path.join(resources,name)).href);
	state='packaged-dependencies';
	const {createZrokAdmission,isZrokIssuer,ZROK_COMGU_PORT}=await load('zrok-ingress.mjs');
	const {createGateway}=await load('gateway.mjs');
	assert.equal(ZROK_COMGU_PORT,43829);
	assert.equal(isZrokIssuer(issuer),true);
	assert.equal(isZrokIssuer(issuer.replace('.shares.','.share.')),false);
	assert.equal(isZrokIssuer(issuer+':443'),false);
	scratch=await mkdtemp(path.join(e.RUNNER_TEMP,'comgu-packaged-zrok-qa-'));
	const db=path.join(scratch,'zrok-pair.json');
	let port,probes=0;
	let scope=true;
	const proofVerifier=async proof=>{
		++probes;assert.equal(proof.issuer,issuer);
		assert.match(proof.path,/^\/\.well-known\/comgu-route-check\/[A-Za-z0-9_-]{32}$/);
		const first=await web(port,proof.path);
		assert.equal(first.code,200);assert.equal(first.body,proof.response);
		assert.equal((await web(port,proof.path)).code,404);
	};
	const consent=createZrokAdmission(issuer,proofVerifier,()=>scope);
	const z=await createGateway({issuer,db,provider:'zrok',zrokAdmission:consent.serve,readFixture:()=> 'fixed synthetic canary',pinStyle:'grouped'});
	port=await open(z.app,ZROK_COMGU_PORT);
	assert.equal(port,ZROK_COMGU_PORT);
	state='pre-admission';
	assert.deepEqual(await Promise.all(['/mcp',resourceMeta,asMeta].map(async p=>(await web(port,p)).code)),[404,404,404]);
	await assert.rejects(access(db),{code:'ENOENT'});
	assert.equal(probes,0);
	state='local-admission';
	await consent.prove(async()=>true);
	assert.equal(probes,1);
	const challenge=await web(port,'/mcp');
	assert.equal(challenge.code,401);
	assert.equal(challenge.headers['www-authenticate'],'Bearer resource_metadata="'+issuer+resourceMeta+'"');
	assert.equal((await web(port,'/mcp',{authority:otherHost,headers:{'X-Forwarded-Host':host}})).code,403);
	assert.deepEqual(JSON.parse((await web(port,resourceMeta)).body).authorization_servers,[issuer]);
	assert.equal(JSON.parse((await web(port,asMeta)).body).issuer,issuer);

	state='local-confidential-pkce';
	const client=await z.pairing.arm({manual:true}),verifier='X'.repeat(43);
	const redirect='https://oauth-redirect.googleusercontent.com/r/comgu-packaged-qa';
	const values={response_type:'code',client_id:client.client,redirect_uri:redirect,
		code_challenge:createHash('sha256').update(verifier).digest('base64url'),code_challenge_method:'S256',state:'packaged-fixture-state',resource:audience};
	const authorize=await web(port,'/authorize?'+new URLSearchParams(values));
	assert.equal(authorize.code,200);
	const confirmation=/name="confirmation" value="([^"]+)"/.exec(authorize.body)?.[1];
	assert.ok(confirmation);
	const page=await web(port,'/authorize',{method:'POST',headers:{Origin:issuer,'Content-Type':'application/x-www-form-urlencoded'},
		body:new URLSearchParams({...values,confirmation,pin:client.pin}).toString()});
	assert.equal(page.code,200);
	const callback=new URL(/id="continue" href="([^"]+)"/.exec(page.body)?.[1]?.replaceAll('&amp;','&'));
	assert.equal(callback.origin+callback.pathname,redirect);
	assert.equal(callback.searchParams.get('state'),values.state);
	const tokenReq={method:'POST',headers:{Authorization:'Basic '+Buffer.from(client.client+':'+client.secret).toString('base64'),
		'Content-Type':'application/x-www-form-urlencoded'},body:new URLSearchParams({
		grant_type:'authorization_code',code:callback.searchParams.get('code'),redirect_uri:redirect,code_verifier:verifier,resource:audience}).toString()};
	assert.equal((await web(port,'/token',{...tokenReq,headers:{...tokenReq.headers,Origin:issuer}})).code,403);
	const exchange=await web(port,'/token',tokenReq);
	assert.equal(exchange.code,200);
	const token=JSON.parse(exchange.body).access_token;
	assert.ok(typeof token==='string'&&token.length>0);
	state='cross-provider-scope';
	const rpc={method:'POST',headers:{'Content-Type':'application/json',Authorization:'Bearer '+token},
		body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/call',params:{name:'read_fixture',arguments:{}}})};
	const read=await web(port,'/mcp',rpc);
	assert.equal(read.code,200);
	assert.deepEqual(JSON.parse(read.body).result.content,[{type:'text',text:'fixed synthetic canary'}]);
	const t=await createGateway({issuer:other,db:path.join(scratch,'other-pair.json'),readFixture:()=> 'other canary'});
	const tPort=await open(t.app);
	assert.equal(JSON.parse((await web(tPort,asMeta,{authority:otherHost})).body).issuer,other);
	assert.equal((await web(tPort,'/mcp',{...rpc,authority:otherHost})).code,401);
	state='restart-pair-continuity';
	const bytes=await readFile(db);
	scope=false;
	const expected404={code:404,body:''};
	for(const url of ['/mcp',resourceMeta,asMeta,'/authorize','/token']){
		const response=await web(port,url);
		assert.deepEqual({code:response.code,body:response.body},expected404);
	}
	assert.equal((await web(port,'/mcp',{...rpc,authority:otherHost})).code,403);
	consent.close();
	await new Promise((resolve,reject)=>z.app.close(error=>error?reject(error):resolve()));
	servers.splice(servers.indexOf(z.app),1);
	scope=true;
	const restarted=createZrokAdmission(issuer,proofVerifier,()=>scope);
	const resumed=await createGateway({issuer,db,provider:'zrok',zrokAdmission:restarted.serve,readFixture:()=> 'fixed synthetic canary',pinStyle:'grouped'});
	assert.equal(await open(resumed.app,ZROK_COMGU_PORT),port);
	assert.equal(await resumed.pairing.canResume(),true);
	assert.equal((await web(port,'/mcp',rpc)).code,404);
	await restarted.prove(()=>resumed.pairing.canResume());
	assert.equal(probes,2);
	assert.equal((await web(port,resourceMeta)).code,200);
	assert.equal((await web(port,'/mcp')).code,401);
	const after=await web(port,'/mcp',rpc);
	assert.equal(after.code,200);
	assert.deepEqual(JSON.parse(after.body).result.content,[{type:'text',text:'fixed synthetic canary'}]);
	assert.deepEqual(await readFile(db),bytes);
	await resumed.pairing.revoke();
	assert.equal((await web(port,'/mcp',rpc)).code,401);
	console.log('PASS packaged zrok2 fixed-port restart, unchanged confidential PKCE pair, scoped 404 and revocation. No hosted zrok or Gemini.');
}
try{await main();}catch{process.stderr.write('Packaged zrok fixture failed: '+state+'\n');process.exitCode=1;}
finally{
	for(const app of servers.reverse())await new Promise(resolve=>app.close(resolve));
	if(scratch)await rm(scratch,{recursive:true,force:true,maxRetries:3,retryDelay:100});
}
