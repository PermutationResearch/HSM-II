import {AppBridge} from '@modelcontextprotocol/ext-apps/app-bridge';
import {PostMessageTransport} from '@modelcontextprotocol/ext-apps';

// This host only accepts the bundled private research app; no arbitrary remote HTML.
window.mountResearchMcpApp=async function mountResearchMcpApp(container, event){
 const uri=event.resource_uri;
 if(uri!=='ui://research/workspace')throw Error('Unsupported MCP app resource');
 const response=await fetch(new URL('mcp-app-resource',location.href));
 if(!response.ok)throw Error('MCP app resource unavailable');
 const resource=await response.json();
 if(resource.uri!==uri||resource.mimeType!=='text/html;profile=mcp-app')throw Error('Invalid MCP app resource');
 const frame=document.createElement('iframe');frame.title='Research workspace MCP app';frame.setAttribute('sandbox','allow-scripts');frame.referrerPolicy='no-referrer';frame.style.width='100%';frame.style.height='800px';frame.style.border='0';
 container.append(frame);
 const bridge=new AppBridge(null,{name:'Research chat',version:'1.0.0'},{serverTools:{}},{hostContext:{theme:document.documentElement.dataset.theme||'dark',displayMode:'inline',availableDisplayModes:['inline']}});
 bridge.onsizechange=({height})=>{if(Number.isFinite(height)&&height>0)frame.style.height=`${Math.min(12000,Math.max(120,Math.ceil(height)))}px`};
 bridge.oncalltool=async params=>{const result=await fetch(new URL('mcp-app-tool',location.href),{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(params)});if(!result.ok)throw Error('MCP app tool denied');return result.json()};
 bridge.oninitialized=async()=>{await bridge.sendToolInput({arguments:event.arguments||{}});await bridge.sendToolResult({content:[{type:'text',text:'Research workspace result'}],structuredContent:event.data,isError:false})};
 const observer=new MutationObserver(()=>bridge.setHostContext({theme:document.documentElement.dataset.theme||'dark',displayMode:'inline',availableDisplayModes:['inline']}));observer.observe(document.documentElement,{attributes:true,attributeFilter:['data-theme']});
 frame.addEventListener('load',()=>{bridge.connect(new PostMessageTransport(frame.contentWindow,frame.contentWindow)).catch(()=>{container.append('MCP app connection failed.')})},{once:true});
 const csp="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; object-src 'none'";
 frame.srcdoc=resource.text.replace(/<head>/i,`<head><meta http-equiv="Content-Security-Policy" content="${csp}">`);
 return ()=>{observer.disconnect();bridge.teardownResource().catch(()=>{});bridge.close().catch(()=>{})};
};
