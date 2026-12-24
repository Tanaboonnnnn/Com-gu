// Synthetic envelope helpers. No connector host, key or installed profile is read.
export function coreWire(row) {
  if (row.operation === 'initialize') {
    return {headers:{},body:{jsonrpc:'2.0',id:1,method:'initialize',params:{
      protocolVersion:row.requestVersion,capabilities:{},
      clientInfo:{name:row.id.startsWith('dotmai.')?'generic-dotmai-consumer-fixture':'generic-chatgpt-consumer-fixture',version:'1.0.0'}
    }}};
  }
  if(row.operation!=='tools/list')throw Error('unsupported fixture');
  return {headers:{'MCP-Protocol-Version':row.requestVersion,'Mcp-Method':row.operation},
    body:{jsonrpc:'2.0',id:1,method:row.operation,params:{_meta:{
      'io.modelcontextprotocol/protocolVersion':row.requestVersion,
      'io.modelcontextprotocol/clientCapabilities':{}
    }}}};
}
