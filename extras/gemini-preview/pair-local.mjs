import {createGateway} from './gateway.mjs';
import {join} from 'node:path';
const issuer=process.argv[2];
const port=Number(process.argv[3]);
try{
 if(!process.stdout.isTTY)throw Error('local terminal required');
 if(!Number.isInteger(port)||port<1024||port>65535)throw Error('port');
 const {pairing}=await createGateway({issuer,db:join(process.env.LOCALAPPDATA,'ComGuGeminiPreview','pairing.json')});
 const url='http://127.0.0.1:'+port+'/.well-known/oauth-protected-resource/mcp';
 const r=await fetch(url,{signal:AbortSignal.timeout(2500),redirect:'error'});
 if(!r.ok||(await r.json()).resource!==issuer+'/mcp')throw Error('gateway offline');
 const {pin,client,secret}=await pairing.arm({manual:true});
 console.log('Gemini MCP URL: '+issuer+'/mcp');
 console.log('Client ID     (Gemini settings): '+client);
 console.log('Client Secret (Gemini settings): '+secret);
 console.log('Pairing code  (ComGu approval page only, 5 minutes): '+pin);
 console.log('Do not share these values. Opening this shortcut again replaces unapproved credentials.');
}catch{console.error('Cannot arm pairing. Make sure the gateway is running and not already paired.');process.exitCode=1;}
