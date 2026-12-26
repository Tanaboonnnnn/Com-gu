import {makeServer} from './boundary.mjs';
import {createPairing,PairingDenied} from './pairing.mjs';
import {isZrokIssuer} from './zrok-ingress.mjs';
import {appendFileSync,statSync,truncateSync} from 'node:fs';
import {dirname,join} from 'node:path';
import {createHmac,randomBytes,timingSafeEqual} from 'node:crypto';

const cap=8192;
const prm='/.well-known/oauth-protected-resource';
const as='/.well-known/oauth-authorization-server';
const escape=v=>String(v).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const authFields=['response_type','client_id','redirect_uri','code_challenge','code_challenge_method','state','resource'];
function output(res,status,data,headers={}){
 res.writeHead(status,{'Cache-Control':'no-store','X-Content-Type-Options':'nosniff','Referrer-Policy':'no-referrer','Content-Type':'application/json',...headers});
 res.end(typeof data==='string'?data:JSON.stringify(data));
}
async function parse(req,type){
 if((req.headers['content-type']??'').split(';')[0].trim()!==type)throw Error('type');
 if(Number(req.headers['content-length']??0)>cap)throw Error('size');
 const chunks=[];let len=0;
 for await(const c of req){len+=c.length;if(len>cap)throw Error('size');chunks.push(c);}
 const s=Buffer.concat(chunks).toString('utf8');
 if(type==='application/json')return JSON.parse(s);
 const p=new URLSearchParams(s);
 if([...p.keys()].length!==new Set(p.keys()).size)throw Error('duplicate');
 return Object.fromEntries(p);
}
const googleCallbackHosts=new Set(['oauth-redirect.googleusercontent.com','oauth-redirect-sandbox.googleusercontent.com','oauth-redirect-test.googleusercontent.com']);
function googleCallback(v){
 if(typeof v!=='string'||v.length>512)return false;
 try{const u=new URL(v);return u.protocol==='https:'&&googleCallbackHosts.has(u.host)&&!u.username&&!u.password&&!u.search&&!u.hash&&/^\/(a|r)\/[A-Za-z0-9._~/-]+$/.test(u.pathname)&&u.href===v;}catch{return false;}
}
const policy={'Content-Type':'text/html; charset=utf-8','Content-Security-Policy':"default-src 'none'; form-action 'self' "+[...googleCallbackHosts].map(h=>'https://'+h).join(' ')+"; base-uri 'none'; frame-ancestors 'none'",'X-Frame-Options':'DENY','Referrer-Policy':'same-origin'};
export async function createGateway({issuer,db,readFixture,workspaceCore,workspaceGrant,pinStyle,onWorkspaceActivity,provider,zrokAdmission,extendedTools}){
 const zrok=provider==='zrok';
 if((provider!==undefined&&!zrok)||isZrokIssuer(issuer)!==zrok||(zrok&&typeof zrokAdmission!=='function'))
   throw Error('Invalid zrok gateway mode');
 const pairing=await createPairing({issuer,db,acceptRedirect:googleCallback,pinStyle});
 const resource=issuer+'/mcp';
 const consentText=workspaceGrant?.root?.name
   ? '<h1>Connect Gemini to your approved ComGu workspace</h1><p>Workspace: <strong>'+escape(workspaceGrant.root.name)+'</strong></p>'+
     (workspaceGrant.levels ? '<p>Maximum access: '+escape(workspaceGrant.levels)+'</p>' : '')+
     '<p>Gemini can use only the workspace tools you enabled. It cannot access your other folders, chat sessions, or computer controls.</p>'
   : workspaceCore
   ? '<h1>Connect the isolated ComGu test workspace</h1><p>Gemini can use enabled text reading, file search and patch tools in the test workspace only. It does not grant access to your other folders or control of your computer.</p>'
   : '<h1>Connect your ComGu test fixture</h1><p>This grants read-only access to one synthetic fixture.</p>';
 const {origin:publicOrigin,hostname}=new URL(issuer);
 const mount=issuer.slice(publicOrigin.length);
 // RFC 9728 inserts the well-known component before the resource path.
 const metadata=publicOrigin+prm+mount+'/mcp';
 // Tailscale strips each public mount before proxying. Accept only the
 // exact loopback targets here, not a second copy of the public prefix.
 const resources=mount?[prm+'/mcp',prm+'/mcp/']:[prm,prm+'/mcp'];
 const authorities=mount?[as,as+'/']:[as];
 // Desktop setup pre-registers a confidential client. Keep dynamic
 // registration available only for the legacy standalone gateway.
 const confidential=!!mount||zrok;
 const methods=confidential?['client_secret_basic','client_secret_post']:['client_secret_post','client_secret_basic','none'];
 const formKey=randomBytes(32);
 const mac=(x,expires)=>createHmac('sha256',formKey).update(JSON.stringify([expires,...authFields.map(k=>x[k]??'')])).digest('base64url');
 const confirmation=x=>{const expires=String(Date.now()+120000);return expires+'.'+mac(x,expires);};
 const verified=x=>{
   const m=/^(\d{13})\.([A-Za-z0-9_-]{43})$/.exec(x.confirmation??'');
   return !!m&&Date.now()<Number(m[1])&&timingSafeEqual(Buffer.from(m[2]),Buffer.from(mac(x,m[1])));
 };
 const diagnostic=join(dirname(db),'handshake-status.ndjson');
 const report=(phase,info={})=>{
  // A defaulted audience is not evidence that the client sent a resource.
  if(info.hasResource===false)info.resourceMatches=false;
  try{
   try{if(statSync(diagnostic).size>16384)truncateSync(diagnostic,0);}catch(e){if(e.code!=='ENOENT')return;}
   appendFileSync(diagnostic,JSON.stringify({time:new Date().toISOString(),phase,...info})+'\n',{mode:0o600});
  }catch{}
 };
 // Only allowlisted, credential-free reason strings reach the local diagnostic.
 const rejectionReason=error=>typeof error?.reason==='string'&&/^[a-zA-Z][a-zA-Z0-9]{0,31}$/.test(error.reason)?error.reason:'invalidRequest';
 const toRequest=x=>({client:x.client_id,redirect:x.redirect_uri,challenge:x.code_challenge,method:x.code_challenge_method,state:x.state,resource:x.resource??resource});
 const approvalForm=(x,retry=false)=>{
   const hidden=authFields.filter(k=>x[k]!=null).map(k=>'<input type="hidden" name="'+k+'" value="'+escape(x[k])+'">').join('');
   const hint=retry?'<p role="alert">ComGu could not approve this request. Paste the Pairing code, not the Client Secret. If the code expired, start again in Setup.</p>':'';
   return '<!doctype html><html lang="en"><meta charset="utf-8"><title>ComGu pairing</title>'+consentText+hint+
     '<p>Enter the pairing code shown in ComGu on your Windows computer.</p><form method="post" action="'+mount+'/authorize">'+hidden+
     '<input type="hidden" name="confirmation" value="'+confirmation(x)+'"><label>Pairing code <input type="password" name="pin" autocomplete="off" required></label><button>Approve once</button></form></html>';
 };
 const app=makeServer({verify:pairing.verify,resolvePrincipal:pairing.principal,extendedTools,readFixture,workspaceCore,workspaceGrant,onWorkspaceActivity,resourceMetadata:metadata,mountedHost:mount?hostname:undefined,zrokHost:zrok?hostname:undefined,zrokAdmission,otherRoute:async(req,res)=>{
  let phase='unknown';
  try{
   if(!req.url?.startsWith('/')||req.url.startsWith('//')||req.url.length>4096)return output(res,404,{error:'not_found'});
   const u=new URL(req.url,issuer);
   if(u.origin!==publicOrigin||u.pathname!==req.url.split('?')[0]||req.url.includes('#'))return output(res,404,{error:'not_found'});
   const path=u.pathname;
   if(['/authorize','/register','/token'].includes(path))phase=req.method+' '+path;
   if(req.method==='GET'&&resources.includes(path)&&!u.search)return output(res,200,{resource,authorization_servers:[issuer],scopes_supported:['mcp'],bearer_methods_supported:['header']});
   if(req.method==='GET'&&authorities.includes(path)&&!u.search)return output(res,200,{issuer,authorization_endpoint:issuer+'/authorize',token_endpoint:issuer+'/token',...(!confidential&&{registration_endpoint:issuer+'/register'}),response_types_supported:['code'],grant_types_supported:['authorization_code','refresh_token'],code_challenge_methods_supported:['S256'],token_endpoint_auth_methods_supported:methods,scopes_supported:['mcp']});
   if(!confidential&&req.method==='POST'&&path==='/register'&&!u.search){
    const x=await parse(req,'application/json');
    const redirects=Array.isArray(x?.redirect_uris)?x.redirect_uris:[];
    report(phase,{redirectCount:Math.min(redirects.length,10),allowedCount:redirects.slice(0,10).filter(googleCallback).length,authMethodSupported:methods.includes(x?.token_endpoint_auth_method??'client_secret_basic')});
    if(redirects.length<1||redirects.length>10)throw Error('metadata');
    const authMethod=x.token_endpoint_auth_method??'client_secret_basic';
    if(!methods.includes(authMethod))throw Error('metadata');
    const c=await pairing.register({redirects,authMethod});
    report(phase,{accepted:true});
    return output(res,201,{client_id:c.client,...(c.secret?{client_secret:c.secret,client_secret_expires_at:0}:{}),redirect_uris:x.redirect_uris,token_endpoint_auth_method:authMethod,grant_types:['authorization_code','refresh_token'],response_types:['code']});
   }
   if(req.method==='GET'&&path==='/authorize'){
    if([...u.searchParams.keys()].length!==new Set(u.searchParams.keys()).size)throw Error('duplicate');
    const x=Object.fromEntries(u.searchParams);
    const checks=await pairing.inspectAuthorization(toRequest(x));
    report(phase,{hasClient:!!x.client_id,hasState:!!x.state,hasChallenge:!!x.code_challenge,callbackAllowed:googleCallback(x.redirect_uri),hasResource:!!x.resource,pkceS256:x.code_challenge_method==='S256',responseCode:x.response_type==='code',...checks});
    if(x.response_type!=='code'||!googleCallback(x.redirect_uri)||!Object.values(checks).every(Boolean))throw Error('not valid');
    return output(res,200,approvalForm(x),policy);
   }
   if(req.method==='POST'&&path==='/authorize'&&!u.search){
    const origin=req.headers.origin;
    report(phase,{originMode:!origin?'absent':origin==='null'?'null':origin===publicOrigin?'same':'other'});
    if(req.headersDistinct.origin?.length>1||(zrok?origin!==publicOrigin:origin&&origin!==publicOrigin&&origin!=='null'))throw Error('origin');
    const x=await parse(req,'application/x-www-form-urlencoded');
    const confirmationValid=verified(x);
    report(phase,{hasClient:!!x.client_id,hasState:!!x.state,hasChallenge:!!x.code_challenge,callbackAllowed:googleCallback(x.redirect_uri),hasPin:!!x.pin,confirmationPresent:!!x.confirmation,confirmationValid,responseCode:x.response_type==='code',...await pairing.inspectAuthorization(toRequest(x))});
    if(!confirmationValid||x.response_type!=='code'||!googleCallback(x.redirect_uri))throw Error('not valid');
    let code;
    try { code=await pairing.authorize(toRequest(x),x.pin); }
    catch(error){
      if(pinStyle!=='grouped')throw error;
      report(phase,{accepted:false});
      return output(res,400,approvalForm(x,true),policy);
    }
    report(phase,{accepted:true});
    const next=new URL(x.redirect_uri);
    next.searchParams.set('code',code);next.searchParams.set('state',x.state);
    return output(res,200,'<!doctype html><html lang="en"><meta charset="utf-8"><title>ComGu approved</title><h1>ComGu approval accepted</h1><p>Return to Gemini to complete the connection. Do not submit the pairing code again.</p><p><a id="continue" href="'+escape(next.href)+'" rel="noreferrer">Continue to Gemini</a></p></html>',{...policy,'Referrer-Policy':'no-referrer'});
   }
   if(req.method==='POST'&&path==='/token'&&!u.search){
    const x=await parse(req,'application/x-www-form-urlencoded');
    report(phase,{codeGrant:x.grant_type==='authorization_code',refreshGrant:x.grant_type==='refresh_token',hasVerifier:!!x.code_verifier,hasClient:!!x.client_id,hasSecret:!!x.client_secret,hasRefreshToken:!!x.refresh_token,hasResource:!!x.resource,basic:typeof req.headers.authorization==='string'});
    let mode=x.client_secret===undefined?'none':'client_secret_post';
    let client=x.client_id,secret=x.client_secret??'';
    if(req.headers.authorization!==undefined){
     if(x.client_secret!==undefined||x.client_id!==undefined||!/^Basic [A-Za-z0-9+/=]+$/i.test(req.headers.authorization))throw new PairingDenied('invalidClientAuth');
     const s=Buffer.from(req.headers.authorization.slice(6),'base64').toString('utf8');
     const i=s.indexOf(':');if(i<=0)throw new PairingDenied('invalidClientAuth');
     client=decodeURIComponent(s.slice(0,i));secret=decodeURIComponent(s.slice(i+1));mode='client_secret_basic';
    }
    if(zrok&&(!secret||!methods.includes(mode)))throw new PairingDenied(secret?'authMethodUnsupported':'missingClientSecret');
    if(x.grant_type==='authorization_code'){
     const tokens=await pairing.exchange({client,secret,authMethod:mode,code:x.code,verifier:x.code_verifier,redirect:x.redirect_uri,resource:x.resource??resource});
     report(phase,{accepted:true});
     return output(res,200,tokens);
    }
    if(x.grant_type==='refresh_token'){
     const tokens=await pairing.refresh({client,secret,authMethod:mode,token:x.refresh_token,resource:x.resource});
     report(phase,{accepted:true});
     return output(res,200,tokens);
    }
    throw new PairingDenied('unsupportedGrant');
   }
   return output(res,404,{error:'not_found'});
  }catch(error){if(phase!=='unknown')report(phase,{accepted:false,reason:rejectionReason(error)});return output(res,400,{error:'invalid_request'});}
 }});
 return {app,pairing};
}
