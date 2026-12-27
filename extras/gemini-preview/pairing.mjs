import {createHash,randomBytes,timingSafeEqual} from 'node:crypto';
import {closeSync,fsyncSync,openSync,readFileSync,renameSync,rmSync,writeSync} from 'node:fs';

// A one-hour access token and a year-long stable refresh token keep a paired
// Gemini Custom App alive without daily re-pairing. Access tokens rotate on
// every renewal; the refresh token deliberately does NOT rotate, because a lost
// refresh response or a Google client replaying a cached refresh token must not
// force the user through Setup again.
const ttl={pair:300000,code:90000,access:3600000,refresh:365*86400000};
// One ComGu route can serve up to eight Gemini accounts at once. Each account
// is its own confidential OAuth client with its own PIN window and tokens.
export const MAX_ACCOUNTS=8;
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
// Reason travels only into the local handshake diagnostic, never to the network client.
export class PairingDenied extends Error{
  constructor(reason='requestDenied'){super('request denied');this.name='PairingDenied';this.reason=reason;}
}
const deny=reason=>{throw new PairingDenied(reason);};
// Persisted JSON is not proof of an active window. In particular a missing
// expiry is neither an expired client that can be replaced nor a usable grant.
const validTime=value=>Number.isSafeInteger(value)&&value>0;
const active=until=>validTime(until)&&Date.now()<until;
const expired=until=>validTime(until)&&until<=Date.now();
const clientReady=s=>safe(s.client?.id)&&safe(s.client?.secret);
const windowOpen=s=>s.paired===undefined&&s.code===undefined&&s.tokens===undefined&&
  safe(s.pair?.pin)&&active(s.pair.until)&&Number.isInteger(s.pair.tries)&&s.pair.tries>=0&&s.pair.tries<5;
const resumable=s=>s.paired===true&&s.pair===undefined&&s.code===undefined&&clientReady(s)&&
  safe(s.tokens?.access)&&safe(s.tokens?.refresh)&&validTime(s.tokens.accessUntil)&&
  active(s.tokens.refreshUntil)&&s.tokens.accessUntil<=s.tokens.refreshUntil;
const slotLive=s=>!!(s.paired||s.code||s.tokens||s.pair);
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
  if(!['opaque','grouped'].includes(pinStyle))deny('invalidPinStyle');
  const pinDigest = pin => digest(pinStyle==='grouped'?normalizeGroupedPin(pin):pin);
  const c=redirect?new URL(redirect):null;
  if(!isGeminiIssuer(issuer)||!db||(c?(c.protocol!=='https:'||c.username||c.password||c.hash):typeof acceptRedirect!=='function'))deny('invalidIssuer');
  const audience=issuer+'/mcp';
  const context={issuer,redirect};
  const blank=()=>({version:1,...context});
  // The first account stays in the original top-level fields so an older build
  // can still read and verify it. Additional accounts live in `accounts`.
  function load(){
    let x;
    try{x=JSON.parse(readFileSync(db,'utf8'));}catch(e){if(e.code==='ENOENT')return {issuer,redirect,slots:[]};throw e;}
    if(x.version!==1||x.issuer!==issuer||x.redirect!==redirect)deny('stateMismatch');
    if(x.accounts!==undefined&&!Array.isArray(x.accounts))deny('stateMismatch');
    const primary={};
    for(const key of ['client','pair','code','paired','tokens'])if(x[key]!==undefined)primary[key]=x[key];
    const extra=x.accounts??[];
    if(extra.some(slot=>!slot||typeof slot!=='object'||Array.isArray(slot)))deny('stateMismatch');
    const slots=[primary,...extra].filter(slot=>Object.keys(slot).length>0);
    if(slots.length>MAX_ACCOUNTS)deny('stateMismatch');
    return {issuer,redirect,slots};
  }
  function save(state){
    const slots=state.slots.filter(slot=>slot&&Object.keys(slot).length>0);
    const [primary={},...extra]=slots;
    const out={...blank(),...primary};
    if(extra.length)out.accounts=extra;
    // Durable atomic write: tokens are the only thing keeping the pairing alive
    // across an access-token expiry or an app restart, so fsync before rename.
    const tmp=db+'.'+opaque()+'.tmp';
    const fd=openSync(tmp,'wx',0o600);
    try{writeSync(fd,JSON.stringify(out));fsyncSync(fd);}
    finally{closeSync(fd);}
    try{renameSync(tmp,db);}
    finally{rmSync(tmp,{force:true});}
  }
  function isClient(s,x){return !!s.client&&x.client===s.client.id&&(x.authMethod===undefined||x.authMethod===s.client.authMethod||(s.client.manual&&['client_secret_basic','client_secret_post'].includes(x.authMethod)))&&match(s.client.secret,digest(x.secret));}
  // authorize() reserves the client before the code exchange. A lost exchange or an
  // expired refresh must not lock local Setup forever. Never infer expiry from a
  // missing field or replace a pending code/live token by starting the gateway.
  function expiredPairing(s) {
    if(s.paired!==true || s.pair!==undefined || !clientReady(s)) return false;
    if(s.code && s.tokens===undefined) return safe(s.code.hash) && safe(s.code.challenge) && expired(s.code.until);
    return s.code===undefined && safe(s.tokens?.access) && safe(s.tokens?.refresh) &&
      expired(s.tokens.accessUntil) && expired(s.tokens.refreshUntil);
  }
  // Only a provably expired slot may be pruned. A malformed slot is never
  // treated as expired, so a damaged profile cannot be overwritten by arming.
  function slotExpired(s) {
    if(expiredPairing(s)) return true;
    return s.paired===undefined && s.code===undefined && s.tokens===undefined && s.pair!==undefined &&
      validTime(s.pair.until) && s.pair.until<=Date.now();
  }
  function newTokens(state,slot,rotateRefresh=true){
    const now=Date.now(),access=opaque();
    let opaqueRefresh;
    if(rotateRefresh||!safe(slot.tokens?.refresh)||!validTime(slot.tokens.refreshUntil)){
      opaqueRefresh=opaque();
      slot.tokens={access:digest(access),accessUntil:now+ttl.access,refresh:digest(opaqueRefresh),refreshUntil:now+ttl.refresh};
    }else{
      // Keep the same refresh digest and expiry across renewals. A client that
      // missed a response, retried, or restored a slightly older token stays paired.
      slot.tokens={...slot.tokens,access:digest(access),accessUntil:now+ttl.access};
    }
    save(state);
    // RFC 6749 §6: omit refresh_token on renewal when it is unchanged. We store
    // only its SHA-256 digest, so it is never returned again after the code exchange.
    const response={token_type:'Bearer',access_token:access,expires_in:ttl.access/1000,scope:'mcp'};
    if(rotateRefresh)response.refresh_token=opaqueRefresh;
    return response;
  }
  const slotFor=(state,client)=>state.slots.find(slot=>slot.client?.id===client);
  return Object.freeze({
    async canResume(){
      return load().slots.some(resumable);
    },
    async accounts(){
      const slots=load().slots;
      return {paired:slots.filter(resumable).length,pending:slots.filter(windowOpen).length,limit:MAX_ACCOUNTS};
    },
    async arm({manual=false,add=false}={}){
      const state=load();
      if(add&&manual!==true)deny('manualRequired');
      const live=state.slots.filter(slotLive);
      if(!add&&live.length&&!(manual===true&&live.every(slotExpired)))deny('pairingActive');
      state.slots=state.slots.filter(slot=>!slotExpired(slot));
      if(state.slots.length>=MAX_ACCOUNTS)deny('pairingLimit');
      const pin=pinStyle==='grouped'?groupedPin():opaque();
      const slot={pair:{pin:pinDigest(pin),until:Date.now()+ttl.pair,tries:0}};
      if(manual){
        const client=opaque(), secret=opaque();
        slot.client={id:client,secret:digest(secret),authMethod:'client_secret_basic',manual:true,redirects:[]};
        state.slots.push(slot);save(state);return {pin,client,secret};
      }
      state.slots.push(slot);save(state);
      return {pin};
    },
    async register({redirect:r,redirects=r?[r]:[],authMethod}){
      const state=load();
      const slot=[...state.slots].reverse().find(item=>item.pair!==undefined);
      if(!slot||!windowOpen(slot))deny('windowInactive');
      if(slot.client)deny('clientExists');
      if(!Array.isArray(redirects)||redirects.length<1||redirects.length>10||new Set(redirects).size!==redirects.length||!redirects.every(v=>redirect?v===redirect:acceptRedirect(v)))deny('redirectRejected');
      if(!['client_secret_post','client_secret_basic','none'].includes(authMethod))deny('authMethodUnsupported');
      const client=opaque(), secret=authMethod==='none'?'':opaque();
      slot.client={id:client,secret:digest(secret),authMethod,redirects};save(state);
      return {client,secret,authMethod};
    },
    async authorize(x,pin){
      const state=load();
      const slot=slotFor(state,x.client);
      if(!slot)deny('clientMismatch');
      if(!windowOpen(slot))deny('windowInactive');
      if(!clientReady(slot))deny('clientNotReady');
      if(x.method!=='S256')deny('methodUnsupported');
      if(!safe(x.challenge))deny('challengeInvalid');
      if(x.resource!==audience)deny('resourceMismatch');
      if(!validState(x.state))deny('stateInvalid');
      const redirects=slot.client.redirects??[slot.client.redirect];
      const allowed=redirects.includes(x.redirect)||(slot.client.manual&&redirects.length===0&&(redirect?x.redirect===redirect:acceptRedirect(x.redirect)));
      if(!allowed)deny('callbackMismatch');
      if(!match(slot.pair.pin,pinDigest(pin))){slot.pair.tries++;save(state);deny('pinMismatch');}
      if(slot.client.manual)slot.client.redirects=[x.redirect];
      delete slot.pair;
      const code=opaque();
      slot.code={hash:digest(code),challenge:x.challenge,redirect:x.redirect,until:Date.now()+ttl.code};
      slot.paired=true;
      save(state);
      return code;
    },
    async inspectAuthorization(x){
      const state=load(), slot=slotFor(state,x.client), redirects=slot?.client?.redirects??[slot?.client?.redirect];
      return {windowActive:!!slot&&windowOpen(slot),clientMatches:!!slot?.client&&slot.client.id===x.client,callbackMatches:!!slot?.client&&(redirects.includes(x.redirect)||(slot.client.manual&&redirects.length===0&&(redirect?x.redirect===redirect:acceptRedirect(x.redirect)))),pkceShape:safe(x.challenge)&&x.method==='S256',resourceMatches:x.resource===audience,stateValid:validState(x.state)};
    },
    async exchange(x){
      const state=load();
      const slot=slotFor(state,x.client);
      if(!slot)deny('clientMismatch');
      if(slot.paired!==true||slot.pair!==undefined||slot.tokens!==undefined||!clientReady(slot)||!active(slot.code?.until))deny('codeStateInvalid');
      if(!isClient(slot,x))deny('clientMismatch');
      if(!safe(x.code)||!match(slot.code.hash,digest(x.code)))deny('codeInvalid');
      if(x.redirect!==(slot.code.redirect??slot.client.redirect))deny('callbackMismatch');
      if(x.resource!==audience)deny('resourceMismatch');
      if(typeof x.verifier!=='string'||!/^[A-Za-z0-9._~-]{43,128}$/.test(x.verifier)||!match(slot.code.challenge,digest(x.verifier)))deny('verifierInvalid');
      delete slot.code;
      return newTokens(state,slot,true);
    },
    async refresh(x){
      const state=load();
      const slot=slotFor(state,x.client);
      if(!slot)deny('clientMismatch');
      if(!resumable(slot))deny(slot.tokens&&expired(slot.tokens.refreshUntil)?'refreshExpired':'pairingNotResumable');
      if(!isClient(slot,x))deny('clientMismatch');
      if(!safe(x.token)||!match(slot.tokens.refresh,digest(x.token)))deny('refreshInvalid');
      if(x.resource!==undefined&&x.resource!==audience)deny('resourceMismatch');
      return newTokens(state,slot,false);
    },
    async verify(token){
      return load().slots.some(slot=>resumable(slot)&&active(slot.tokens.accessUntil)&&safe(token)&&match(slot.tokens.access,digest(token)));
    },
    async principal(token){
      const slot=load().slots.find(item=>resumable(item)&&active(item.tokens.accessUntil)&&safe(token)&&match(item.tokens.access,digest(token)));
      // Stable across access-token refresh, but changes when this OAuth client is re-paired.
      return slot?digest(JSON.stringify([issuer,slot.client.id])):null;
    },
    isCurrentPrincipal(principal){
      return load().slots.some(slot=>resumable(slot)&&safe(principal)&&match(principal,digest(JSON.stringify([issuer,slot.client.id]))));
    },
    async revoke(){save({issuer,redirect,slots:[]});}
  });
}
