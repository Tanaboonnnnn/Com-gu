const protocol='2025-06-18';
const acceptedProtocols=new Set(['2025-03-26',protocol,'2025-11-25']);
// Text results stay bounded by the Core's own 120 KiB read/find cap; the larger
// envelope carries native image blocks (view_image) that are base64-encoded.
const capacity=8*1024*1024+128*1024;

function validateEndpoint(value){
 const url=new URL(value);
 if(url.protocol!=='http:'||url.hostname!=='127.0.0.1'||!url.port||url.search||url.hash||url.username||url.password||!/^\/mcp\/core\/[A-Za-z0-9_-]{43}$/.test(url.pathname))throw new Error('Invalid local Core endpoint');
 return url;
}

export function createLocalSession({resolveEndpoint,localHandler,ttlMs=45000}){
 let cached,pending,nextId=0;
 async function rpc(url,method,params,transport={},notification=false){
  const id=notification?undefined:++nextId;
  const init={method:'POST',redirect:'error',signal:AbortSignal.timeout(6500),headers:{...transport,'content-type':'application/json',accept:'application/json, text/event-stream'},body:JSON.stringify({jsonrpc:'2.0',id,method,params})};
  // Desktop already owns the scoped Core. Use the same MCP wire format in memory;
  // only the standalone fixture needs network I/O and a validated local endpoint.
  const r=localHandler?await localHandler.fetch(new Request(url,init)):await fetch(url,init);
  if(notification){if(r.status!==202){await r.body?.cancel();throw new Error('Local Core notification failed');}return;}
  if(!r.ok||!r.body){await r.body?.cancel();throw new Error('Local Core request failed');}
  const chunks=[];let len=0;const reader=r.body.getReader();
  for(;;){
   const {done,value}=await reader.read();if(done)break;
   len+=value.byteLength;if(len>capacity){await reader.cancel();throw new Error('Local Core response too large');}chunks.push(value);
  }
  const body=Buffer.concat(chunks).toString('utf8').trim();
  const events=body.startsWith('{')?[JSON.parse(body)]:body.split(/\r?\n\r?\n/).map(event=>event.split(/\r?\n/).filter(x=>x.startsWith('data:')).map(x=>x.slice(5).trimStart()).join('\n')).filter(Boolean).map(x=>JSON.parse(x));
  const msg=events.find(x=>x?.jsonrpc==='2.0'&&x.id===id);
  if(!msg?.result||msg.error)throw new Error('Local Core response failed');
  return {result:msg.result,session:r.headers.get('mcp-session-id')};
 }
 async function get(){
  if(cached&&cached.expiry>performance.now())return cached;
  if(!pending)pending=(async()=>{
   const url=localHandler?new URL('http://127.0.0.1/mcp'):validateEndpoint(await resolveEndpoint());
   const {result,session}=await rpc(url,'initialize',{protocolVersion:protocol,capabilities:{},clientInfo:{name:'comgu-gemini-sidecar',version:'0.0.1'}});
   if(!acceptedProtocols.has(result.protocolVersion))throw new Error('Invalid Core protocol');
   const transport={'MCP-Protocol-Version':result.protocolVersion,...(session?{'Mcp-Session-Id':session}:{})};
   await rpc(url,'notifications/initialized',{},transport,true);
   const value={url,transport,expiry:performance.now()+ttlMs};
   cached=value;return value;
  })().finally(()=>{pending=undefined;});
  return pending;
 }
 async function request(method,params){
  const current=await get();
  try{return (await rpc(current.url,method,params,current.transport)).result;}
  catch(e){if(cached===current)cached=undefined;throw e;}
 }
 return {
  listTools:async()=> (await request('tools/list',{})).tools,
  callTool:(name,args)=>request('tools/call',{name,arguments:args})
 };
}
