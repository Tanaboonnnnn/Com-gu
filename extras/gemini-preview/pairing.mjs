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
export async function createPairing({db,issuer,redirect=null,acceptRedirect,pinStyle='opaque'}){
  if(!['opaque','grouped'].includes(pinStyle))deny();
  const pinDigest = pin => digest(pinStyle==='grouped'?normalizeGroupedPin(pin):pin);
  const u=new URL(issuer);
  const c=redirect?new URL(redirect):null;
  if(u.protocol!=='https:'||u.origin!==issuer||!db||(c?(c.protocol!=='https:'||c.username||c.password||c.hash):typeof acceptRedirect!=='function'))deny();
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
    if(s.paired!==true || s.pair!==undefined || !safe(s.client?.id) || !safe(s.client?.secret)) return false;
    const now=Date.now();
    const expired=until=>Number.isSafeInteger(until) && until>0 && until<=now;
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
      const s=load();
      return s.paired===true&&safe(s.client?.id)&&safe(s.tokens?.refresh)&&
        Number.isSafeInteger(s.tokens?.refreshUntil)&&Date.now()<s.tokens.refreshUntil;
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
      if(!s.pair||Date.now()>=s.pair.until||s.client||!Array.isArray(redirects)||redirects.length<1||redirects.length>10||new Set(redirects).size!==redirects.length||!redirects.every(v=>redirect?v===redirect:acceptRedirect(v))||!['client_secret_post','client_secret_basic','none'].includes(authMethod))deny();
      const client=opaque(), secret=authMethod==='none'?'':opaque();
      s.client={id:client,secret:digest(secret),authMethod,redirects};save(s);
      return {client,secret,authMethod};
    },
    async authorize(x,pin){
      const s=load();
      if(!s.pair||Date.now()>=s.pair.until||s.pair.tries>=5||!s.client||x.client!==s.client.id||x.method!=='S256'||!safe(x.challenge)||x.resource!==audience||!validState(x.state))deny();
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
      return {windowActive:!!s.pair&&Date.now()<s.pair.until&&s.pair.tries<5,clientMatches:!!s.client&&s.client.id===x.client,callbackMatches:!!s.client&&(redirects.includes(x.redirect)||(s.client.manual&&redirects.length===0&&(redirect?x.redirect===redirect:acceptRedirect(x.redirect)))),pkceShape:safe(x.challenge)&&x.method==='S256',resourceMatches:x.resource===audience,stateValid:validState(x.state)};
    },
    async exchange(x){
      const s=load();
      if(!isClient(s,x)||!s.code||!safe(x.code)||!match(s.code.hash,digest(x.code))||Date.now()>=s.code.until||x.redirect!==(s.code.redirect??s.client.redirect)||x.resource!==audience||typeof x.verifier!=='string'||!/^[A-Za-z0-9._~-]{43,128}$/.test(x.verifier)||!match(s.code.challenge,digest(x.verifier)))deny();
      delete s.code;
      return newTokens(s);
    },
    async refresh(x){
      const s=load();
      if(!isClient(s,x)||!s.tokens||Date.now()>=s.tokens.refreshUntil||!safe(x.token)||!match(s.tokens.refresh,digest(x.token))||(x.resource&&x.resource!==audience))deny();
      return newTokens(s);
    },
    async verify(token){
      const s=load();return !!s.tokens&&Date.now()<s.tokens.accessUntil&&safe(token)&&match(s.tokens.access,digest(token));
    },
    async revoke(){save(blank());}
  });
}
