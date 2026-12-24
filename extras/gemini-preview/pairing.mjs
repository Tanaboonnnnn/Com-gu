import {createHash,randomBytes,timingSafeEqual} from 'node:crypto';
import {readFileSync,writeFileSync,renameSync,rmSync} from 'node:fs';

const ttl={pair:300000,code:90000,access:900000,refresh:30*86400000};
const opaque=()=>randomBytes(32).toString('base64url');
const pinAlphabet='23456789ABCDEFGHJKLMNPQRSTUVWXYZ';
// 12 independent base32 characters = 60 bits; separate from OAuth credentials.
const groupedPin=()=>Array.from(randomBytes(12),b=>pinAlphabet[b&31]).join('').match(/.{4}/g).join('-');
const normalizeGroupedPin=x=>{
  if(typeof x!=='string'||x.length>48||!/^[A-Za-z2-9\s-]+$/.test(x))return null;
  const code=x.toUpperCase().replace(/[\s-]/g,'');
  return /^[23456789A-HJ-NP-Z]{12}$/.test(code)?code:null;
};
const digest=x=>typeof x==='string'&&x.length<=512?createHash('sha256').update(x).digest('base64url'):'';
const match=(a,b)=>typeof a==='string'&&typeof b==='string'&&a.length===43&&b.length===43&&timingSafeEqual(Buffer.from(a),Buffer.from(b));
const safe=x=>typeof x==='string'&&/^[A-Za-z0-9_-]{43}$/.test(x);
const validState=x=>typeof x==='string'&&x.length>0&&x.length<=4096&&/^[ -~]+$/.test(x);
const deny=()=>{throw Error('request denied');};
// Persisted JSON is not proof of an active window. In particular a missing
// expiry is neither an expired client that can be replaced nor a usable grant.
const validTime=value=>Number.isSafeInteger(value)&&value>0;
const active=until=>validTime(until)&&Date.now()<until;
const clientReady=s=>safe(s.client?.id)&&safe(s.client?.secret);
const windowOpen=s=>s.paired===undefined&&s.code===undefined&&s.tokens===undefined&&
  safe(s.pair?.pin)&&active(s.pair.until)&&Number.isInteger(s.pair.tries)&&s.pair.tries>=0&&s.pair.tries<5;
const resumable=s=>s.paired===true&&s.pair===undefined&&s.code===undefined&&clientReady(s)&&
  safe(s.tokens?.access)&&safe(s.tokens?.refresh)&&validTime(s.tokens.accessUntil)&&
  active(s.tokens.refreshUntil)&&s.tokens.accessUntil<=s.tokens.refreshUntil;
// Preserve canonical origin-only clients. The desktop may additionally use
// the one shared HTTPS mount. Do not normalize aliases into an existing pair.
export function isGeminiIssuer(value) {
  try {
    const u = new URL(value);
    return u.protocol === 'https:' &&
      (value === u.origin || (!u.port && value === u.origin + '/comgu'));
  } catch { return false; }
}
export async function createPairing({db,issuer,redirect=null,acceptRedirect,pinStyle='opaque'}){
  if(!['opaque','grouped'].includes(pinStyle))deny();
  const pinDigest = pin => digest(pinStyle==='grouped'?normalizeGroupedPin(pin):pin);
  const c=redirect?new URL(redirect):null;
  if(!isGeminiIssuer(issuer)||!db||(c?(c.protocol!=='https:'||c.username||c.password||c.hash):typeof acceptRedirect!=='function'))deny();
  const audience=issuer+'/mcp';
  const context={issuer,redirect};
  const blank=()=>({version:1,...context});
  function load(){
    let x;
    try{x=JSON.parse(readFileSync(db,'utf8'));}catch(e){if(e.code==='ENOENT')return blank();throw e;}
    if(x.version!==1||x.issuer!==issuer||x.redirect!==redirect)deny();
    return x;
  }
  function save(x){
    const tmp=db+'.'+opaque()+'.tmp';
    try{writeFileSync(tmp,JSON.stringify(x),{flag:'wx',mode:0o600});renameSync(tmp,db);}
    finally{rmSync(tmp,{force:true});}
  }
  function isClient(s,x){return !!s.client&&x.client===s.client.id&&(x.authMethod===undefined||x.authMethod===s.client.authMethod||(s.client.manual&&['client_secret_basic','client_secret_post'].includes(x.authMethod)))&&match(s.client.secret,digest(x.secret));}
  // authorize() reserves the client before the code exchange. A lost exchange or an
  // expired refresh must not lock local Setup forever. Never infer expiry from a
  // missing field or replace a pending code/live token by starting the gateway.
  function expiredPairing(s) {
    if(s.paired!==true || s.pair!==undefined || !clientReady(s)) return false;
    const now=Date.now();
    const expired=until=>validTime(until) && until<=now;
    if(s.code && s.tokens===undefined) return safe(s.code.hash) && safe(s.code.challenge) && expired(s.code.until);
    return s.code===undefined && safe(s.tokens?.access) && safe(s.tokens?.refresh) &&
      expired(s.tokens.accessUntil) && expired(s.tokens.refreshUntil);
  }
  function newTokens(s){
    const access=opaque(),refresh=opaque(),now=Date.now();
    s.tokens={access:digest(access),accessUntil:now+ttl.access,refresh:digest(refresh),refreshUntil:now+ttl.refresh};
    save(s);
    return {token_type:'Bearer',access_token:access,refresh_token:refresh,expires_in:ttl.access/1000,scope:'mcp'};
  }
  return Object.freeze({
    async canResume(){
      return resumable(load());
    },
    async arm({manual=false}={}){
      const s=load();
      if((s.paired || s.code || s.tokens) && !(manual===true && expiredPairing(s))) deny();
      const pin=pinStyle==='grouped'?groupedPin():opaque(), next={...blank(),pair:{pin:pinDigest(pin),until:Date.now()+ttl.pair,tries:0}};
      if(manual){
        const client=opaque(), secret=opaque();
        next.client={id:client,secret:digest(secret),authMethod:'client_secret_basic',manual:true,redirects:[]};
        save(next);return {pin,client,secret};
      }
      save(next);
      return {pin};
    },
    async register({redirect:r,redirects=r?[r]:[],authMethod}){
      const s=load();
      if(!windowOpen(s)||s.client||!Array.isArray(redirects)||redirects.length<1||redirects.length>10||new Set(redirects).size!==redirects.length||!redirects.every(v=>redirect?v===redirect:acceptRedirect(v))||!['client_secret_post','client_secret_basic','none'].includes(authMethod))deny();
      const client=opaque(), secret=authMethod==='none'?'':opaque();
      s.client={id:client,secret:digest(secret),authMethod,redirects};save(s);
      return {client,secret,authMethod};
    },
    async authorize(x,pin){
      const s=load();
      if(!windowOpen(s)||!clientReady(s)||x.client!==s.client.id||x.method!=='S256'||!safe(x.challenge)||x.resource!==audience||!validState(x.state))deny();
      const redirects=s.client.redirects??[s.client.redirect];
      const allowed=redirects.includes(x.redirect)||(s.client.manual&&redirects.length===0&&(redirect?x.redirect===redirect:acceptRedirect(x.redirect)));
      if(!allowed)deny();
      if(!match(s.pair.pin,pinDigest(pin))){s.pair.tries++;save(s);deny();}
      if(s.client.manual)s.client.redirects=[x.redirect];
      delete s.pair;
      const code=opaque();
      s.code={hash:digest(code),challenge:x.challenge,redirect:x.redirect,until:Date.now()+ttl.code};
      s.paired=true;
      save(s);
      return code;
    },
    async inspectAuthorization(x){
      const s=load(), redirects=s.client?.redirects??[s.client?.redirect];
      return {windowActive:windowOpen(s),clientMatches:!!s.client&&s.client.id===x.client,callbackMatches:!!s.client&&(redirects.includes(x.redirect)||(s.client.manual&&redirects.length===0&&(redirect?x.redirect===redirect:acceptRedirect(x.redirect)))),pkceShape:safe(x.challenge)&&x.method==='S256',resourceMatches:x.resource===audience,stateValid:validState(x.state)};
    },
    async exchange(x){
      const s=load();
      if(s.paired!==true||s.pair!==undefined||s.tokens!==undefined||!clientReady(s)||!active(s.code?.until))deny();
      if(!isClient(s,x)||!safe(x.code)||!match(s.code.hash,digest(x.code))||x.redirect!==(s.code.redirect??s.client.redirect)||x.resource!==audience||typeof x.verifier!=='string'||!/^[A-Za-z0-9._~-]{43,128}$/.test(x.verifier)||!match(s.code.challenge,digest(x.verifier)))deny();
      delete s.code;
      return newTokens(s);
    },
    async refresh(x){
      const s=load();
      if(!resumable(s)||!isClient(s,x)||!safe(x.token)||!match(s.tokens.refresh,digest(x.token))||(x.resource!==undefined&&x.resource!==audience))deny();
      return newTokens(s);
    },
    async verify(token){
      const s=load();return resumable(s)&&active(s.tokens.accessUntil)&&safe(token)&&match(s.tokens.access,digest(token));
    },
    async principal(token){
      const s=load();
      if(!resumable(s)||!active(s.tokens.accessUntil)||!safe(token)||!match(s.tokens.access,digest(token)))return null;
      // Stable across access-token refresh, but changes when this single OAuth client is re-paired.
      return digest(JSON.stringify([issuer,s.client.id]));
    },
    isCurrentPrincipal(principal){
      const s=load();
      return resumable(s)&&safe(principal)&&match(principal,digest(JSON.stringify([issuer,s.client.id])));
    },
    async revoke(){save(blank());}
  });
}
