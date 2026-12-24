import http from 'node:http';
const supported = new Set(['2025-03-26','2025-06-18','2025-11-25']);
const limit = 8192;
const workspaceTools = new Set(['read','find','files_patch_v1']);
const extendedNames = new Set(['observe','computer','run_project_task','job_status','job_logs','cancel_job']);
const tool = Object.freeze({name:'read_fixture',description:'Read the single synthetic ComGu connectivity fixture; no arbitrary file access.',inputSchema:{type:'object',properties:{},additionalProperties:false},annotations:{readOnlyHint:true,destructiveHint:false,idempotentHint:true,openWorldHint:false}});
function json(res,status,value,headers={}){
  res.writeHead(status,{'content-type':'application/json; charset=utf-8','cache-control':'no-store','x-content-type-options':'nosniff',...headers});
  res.end(JSON.stringify(value));
}
function rpcError(res,id,code,message){return json(res,200,{jsonrpc:'2.0',id, error:{code,message}});}
function isObject(v){return !!v && typeof v==='object' && !Array.isArray(v);}
async function body(req,maxBytes){
  const chunks=[];let n=0;
  for await(const c of req){n+=c.length;if(n>maxBytes)throw new RangeError('size');chunks.push(c);}
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}
export function makeServer({verify,readFixture,resourceMetadata,mountedHost,zrokHost,zrokAdmission,otherRoute,workspaceCore,workspaceGrant,onWorkspaceActivity,extendedTools,resolvePrincipal}={}){
  if(workspaceCore && (typeof workspaceCore.listTools!=='function'||typeof workspaceCore.callTool!=='function')) throw new TypeError('Invalid workspace Core provider');
  if(workspaceGrant&&(!workspaceCore||typeof workspaceGrant.allowedTools!=='function'||typeof workspaceGrant.requireTool!=='function'))throw new TypeError('Invalid workspace grant');
  if(extendedTools&&(!workspaceCore||typeof resolvePrincipal!=='function'||typeof extendedTools.listTools!=='function'||typeof extendedTools.callTool!=='function'))throw new TypeError('Invalid extended tool provider');
  const cap=workspaceCore?65536:limit;
  // Diagnostics use a local sequence number and allowlisted names only. Never copy
  // client request ids, arguments, content, OAuth values or exception text into Activity.
  let nextCall=0;
  const record=message=>{try{onWorkspaceActivity?.(message);}catch{/* best effort */}};
  async function visibleTools(auth){
    if(!workspaceCore)return [tool];
    const advertised=await workspaceCore.listTools();
    if(!Array.isArray(advertised))throw new TypeError('Invalid Core tools');
    const safe=advertised.filter(item=>isObject(item)&&workspaceTools.has(item.name)&&isObject(item.inputSchema)).map(item=>{
      if(item.name==='read')return {...item,description:'Read numbered lines using workspace-relative paths. Use the header sha256 (raw file bytes) for edits; omit line numbers from text. Follow start_line to continue. No images.'};
      if(item.name==='files_patch_v1')return {...item,annotations:{readOnlyHint:false,destructiveHint:true,idempotentHint:false,openWorldHint:false}};
      return item;
    });
    const allowed=workspaceGrant?await workspaceGrant.allowedTools():null;
    const files=allowed?safe.filter(item=>allowed.includes(item.name)):safe;
    if(!auth||!extendedTools)return files;
    const extra=await extendedTools.listTools(auth);
    return files.concat(extra.filter(item=>isObject(item)&&extendedNames.has(item.name)&&isObject(item.inputSchema)));
  }
  const s=http.createServer({headersTimeout:5000,requestTimeout:10000,maxHeaderSize:16384},async(req,res)=>{
    try{
      const guardedHost=mountedHost??zrokHost;
      if(guardedHost){
        // Both supported proxy paths preserve Host. Only existing Tailscale
        // loopback readiness accepts the own listener as an alternative.
        const host=req.headers.host?.toLowerCase();
        const local='127.0.0.1:'+req.socket.localPort;
        if(req.socket.remoteAddress!=='127.0.0.1'||req.headersDistinct.host?.length!==1||
            (host!==guardedHost&&host!==guardedHost+':443'&&!(mountedHost&&host===local)))
          return json(res,403,{error:'invalid_host'});
        if(req.headersDistinct.authorization?.length>1||req.headersDistinct.origin?.length>1)
          return json(res,403,{error:'invalid_headers'});
        // Browser consent is served by /authorize. MCP and the confidential
        // client token exchange are server-to-server only.
        const endpoint=req.url?.split('?',1)[0];
        if((endpoint==='/mcp'||endpoint==='/token')&&req.headersDistinct.origin)
          return json(res,403,{error:'browser_origin'});
      }
      if(zrokHost && (typeof zrokAdmission!=='function'||zrokAdmission(req,res))) {
        if(!res.headersSent)return json(res,404,{error:'not_found'});
        return;
      }
      if(req.url!=='/mcp')return typeof otherRoute==='function'?await otherRoute(req,res):json(res,404,{error:'not_found'});
      const token=/^Bearer ([A-Za-z0-9_-]{43,256})$/i.exec(req.headers.authorization??'')?.[1];
      if(!token||typeof verify!=='function'||!(await verify(token))){
        return json(res,401,{error:'invalid_token'},{'www-authenticate':resourceMetadata?'Bearer resource_metadata="'+resourceMetadata+'"':'Bearer'});
      }
      const principal=extendedTools?await resolvePrincipal(token):null;
      const auth=principal?Object.freeze({principal,stillAuthorized:async()=>await resolvePrincipal(token)===principal}):null;
      if(req.method!=='POST') {res.writeHead(405,{allow:'POST'});return res.end();}
      if(!/^application\/json(?:;|$)/i.test(req.headers['content-type']??''))return json(res,415,{error:'unsupported_media_type'});
      if(Number(req.headers['content-length']??0)>cap)return json(res,413,{error:'payload_too_large'});
      let q;try{q=await body(req,cap);}catch(e){return json(res,e instanceof RangeError?413:400,{error:'invalid_body'});}
      if(!isObject(q)||q.jsonrpc!=='2.0'||typeof q.method!=='string')return json(res,400,{jsonrpc:'2.0',id:null,error:{code:-32600,message:'Invalid request'}});
      if(q.id===undefined){res.writeHead(202);return res.end();}
      if(typeof q.id!=='string'&&typeof q.id!=='number')return json(res,400,{jsonrpc:'2.0',id:null,error:{code:-32600,message:'Invalid id'}});
      const result=x=>json(res,200,{jsonrpc:'2.0',id:q.id,result:x});
      if(q.method==='initialize'){
        const protocolVersion=supported.has(q.params?.protocolVersion)?q.params.protocolVersion:'2025-11-25';
        return result({protocolVersion,capabilities:{tools:{}},serverInfo:{name:workspaceCore?'comgu-workspace':'comgu-gemini-fixture',version:workspaceCore?'1.0.0':'0.0.1'}});
      }
      if(q.method==='ping')return result({});
      if(q.method==='tools/list'){
        const tools=await visibleTools(auth);
        if(workspaceCore)record('tools/list: '+tools.map(item=>item.name).join(', '));
        return result({tools});
      }
      if(q.method!=='tools/call')return rpcError(res,q.id,-32601,'Method not found');
      const args=q.params?.arguments??{};
      if(workspaceCore){
        const name=q.params?.name;
        const label='#'+(++nextCall)+' '+(workspaceTools.has(name)||extendedNames.has(name)?name:'unsupported');
        const event=status=>record(label+' '+status);
        const deny=()=>{event('denied');return rpcError(res,q.id,-32602,'Tool is not enabled for this workspace');};
        event('received');
        res.once('close',()=>{if(!res.writableFinished)event('client disconnected before response');});
        if(extendedNames.has(name)){
          if(!extendedTools||!auth||!isObject(args)||!await auth.stillAuthorized()||
              !(await extendedTools.listTools(auth)).some(item=>item.name===name))return deny();
          try{
            const value=await extendedTools.callTool(name,args,auth);
            if(!await auth.stillAuthorized()) throw new Error('Pairing changed');
            if(!isObject(value)||!Array.isArray(value.content)) throw new Error('Invalid tool response');
            event(value.isError?'capability rejected':'capability completed');
            return result(value);
          }catch{
            event('capability result unavailable');
            return result({isError:true,content:[{type:'text',text:'Capability result unavailable. Check job status or inspect the current window before retrying.'}]});
          }
        }
        // Discovery is not authorization. A live grant and the dedicated Core both
        // enforce the allowlist; no internal tools/list round trip is needed per call.
        if(name==='apply_patch'){
          event('denied');
          return rpcError(res,q.id,-32602,'Gemini edits changed. Refresh tools/list and read the file before using files_patch_v1 if enabled. No edit was applied.');
        }
        if(!isObject(args)||!workspaceTools.has(name)||(!workspaceGrant&&!(await visibleTools()).some(item=>item.name===name))){
          return deny();
        }
        if(workspaceGrant){
          try{await workspaceGrant.requireTool(name,args.workspace);}
          catch{return deny();}
        }
        try {
          const value=await workspaceCore.callTool(name,args);
          if(!isObject(value)||!Array.isArray(value.content))throw new TypeError('Invalid Core result');
          if(name==='read'&&value.content.some(part=>part?.type==='image')){
            event('unsupported result');
            return result({isError:true,content:[{type:'text',text:'This connector does not display images. Use ComGu Core for image files or read the text files separately.'}]});
          }
          event(value.isError?'core rejected':'core completed');
          return result(value);
        } catch{
          event('core result unavailable');
          return result({isError:true,content:[{type:'text',text:'Workspace Core result unavailable. Check the file before retrying a patch.'}]});
        }
      }
      if(q.params?.name!=='read_fixture'||!isObject(args)||Object.keys(args).length)return rpcError(res,q.id,-32602,'Only read_fixture with no arguments is supported');
      try {
        const value=await readFixture();
        if(typeof value!=='string'||Buffer.byteLength(value)>2048)throw new Error('Invalid fixture');
        return result({content:[{type:'text',text:value}]});
      } catch {return result({isError:true,content:[{type:'text',text:'ComGu fixture unavailable'}]});}
    } catch {
      if(!res.headersSent)json(res,503,{error:'unavailable'});else res.destroy();
    }
  });
  s.maxRequestsPerSocket=30;
  return s;
}
