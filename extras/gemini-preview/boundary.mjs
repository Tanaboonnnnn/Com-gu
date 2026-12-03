import http from 'node:http';
const supported = new Set(['2025-03-26','2025-06-18','2025-11-25']);
const limit = 8192;
const tool = Object.freeze({name:'read_fixture',description:'Read the single synthetic ComGu connectivity fixture; no arbitrary file access.',inputSchema:{type:'object',properties:{},additionalProperties:false},annotations:{readOnlyHint:true,destructiveHint:false,idempotentHint:true,openWorldHint:false}});
function json(res,status,value,headers={}){
  res.writeHead(status,{'content-type':'application/json; charset=utf-8','cache-control':'no-store','x-content-type-options':'nosniff',...headers});
  res.end(JSON.stringify(value));
}
function rpcError(res,id,code,message){return json(res,200,{jsonrpc:'2.0',id, error:{code,message}});}
function isObject(v){return !!v && typeof v==='object' && !Array.isArray(v);}
async function body(req){
  const chunks=[];let n=0;
  for await(const c of req){n+=c.length;if(n>limit)throw new RangeError('size');chunks.push(c);}
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}
export function makeServer({verify,readFixture,resourceMetadata,otherRoute}={}){
  const s=http.createServer({headersTimeout:5000,requestTimeout:10000,maxHeaderSize:16384},async(req,res)=>{
    try{
      if(req.url!=='/mcp')return typeof otherRoute==='function'?await otherRoute(req,res):json(res,404,{error:'not_found'});
      const token=/^Bearer ([A-Za-z0-9_-]{43,256})$/i.exec(req.headers.authorization??'')?.[1];
      if(!token||typeof verify!=='function'||!(await verify(token))){
        return json(res,401,{error:'invalid_token'},{'www-authenticate':resourceMetadata?'Bearer resource_metadata="'+resourceMetadata+'"':'Bearer'});
      }
      if(req.method!=='POST') {res.writeHead(405,{allow:'POST'});return res.end();}
      if(!/^application\/json(?:;|$)/i.test(req.headers['content-type']??''))return json(res,415,{error:'unsupported_media_type'});
      if(Number(req.headers['content-length']??0)>limit)return json(res,413,{error:'payload_too_large'});
      let q;try{q=await body(req);}catch(e){return json(res,e instanceof RangeError?413:400,{error:'invalid_body'});}
      if(!isObject(q)||q.jsonrpc!=='2.0'||typeof q.method!=='string')return json(res,400,{jsonrpc:'2.0',id:null,error:{code:-32600,message:'Invalid request'}});
      if(q.id===undefined){res.writeHead(202);return res.end();}
      if(typeof q.id!=='string'&&typeof q.id!=='number')return json(res,400,{jsonrpc:'2.0',id:null,error:{code:-32600,message:'Invalid id'}});
      const result=x=>json(res,200,{jsonrpc:'2.0',id:q.id,result:x});
      if(q.method==='initialize')return result({protocolVersion:supported.has(q.params?.protocolVersion)?q.params.protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name:'comgu-gemini-fixture',version:'0.0.1'}});
      if(q.method==='ping')return result({});
      if(q.method==='tools/list')return result({tools:[tool]});
      if(q.method!=='tools/call')return rpcError(res,q.id,-32601,'Method not found');
      const args=q.params?.arguments??{};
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
