import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import { chromium, launchOptions } from './playwright-env.mjs';
const root=new URL('../',import.meta.url),now=Math.floor(Date.now()/1000),wallet='0x'+'ab'.repeat(20),nonce='n0ncen0ncen0ncen0nce';
const message=`stocks.test wants you to sign in with your Ethereum account:\n${wallet}\n\nSign in to Robinhood Trenches. This signature proves you control this wallet; it never moves funds and never grants the site any access to them.\n\nURI: http://stocks.test/account\nVersion: 1\nChain ID: 4663\nNonce: ${nonce}\nIssued At: 2026-09-13T00:00:00.000Z\nExpiration Time: 2026-09-13T00:05:00.000Z`;
const participant={wallet,first_seen:now-3600,last_seen:now,logins:1,method:'injected',provider:null,has_email:false};
let signedIn=false,calls=[],signInAvailable=true;
let privy=false,bundleRequests=0;const fakeSurface=`export function mount(el,config,cb){window.__privy={appId:config.email_wallets.app_id,chain:config.chain,calls:[]};const b=document.createElement('button');b.type='button';b.textContent='Log in or sign up';b.id='fake-privy-login';b.addEventListener('click',async()=>{window.__privy.calls.push('login');const r=await fetch('/api/account/privy',{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify({identity_token:'fake.jwt.token',address:'0x'+'cd'.repeat(20)})});const body=await r.json();if(!r.ok){el.append(Object.assign(document.createElement('p'),{textContent:'Session failed: '+body.error,id:'fake-privy-error'}));return;}b.hidden=true;const out=document.createElement('button');out.type='button';out.id='fake-privy-logout';out.textContent='Log out';out.addEventListener('click',()=>{window.__privy.calls.push('logout');out.remove();b.hidden=false;cb.onSignedOut();});el.append(out);cb.onSession(body.participant);});el.append(b);return {unmount(){el.replaceChildren();}};}`;
const config=()=>({schema:'account/v1',chain:{chain_id:4663,name:'Robinhood Chain',rpc_url:'https://rpc.example/4663',explorer:'https://robinhoodchain.blockscout.com'},sign_in:signInAvailable?'available':'unavailable',sign_in_note:signInAvailable?'You sign a message this server wrote.':'signature library not installed',email_wallets:privy?{enabled:true,provider:'privy',app_id:'app123456789',script:'/account-privy.js',note:'Log in with your email, a social account or a wallet; Privy creates a wallet only you control.'}:{enabled:false,provider:null,note:'Email wallet sign-up opens when a wallet provider is configured.'},platform_token:null,participants:{participants:41,email_wallets:0,open_challenges:0,session_ttl_seconds:604800},domain:'stocks.test'});
const b=await chromium.launch(launchOptions());
try{
 const p=await b.newPage({viewport:{width:1300,height:900}});const errors=[];p.on('pageerror',e=>errors.push(e.message));
 // A fake EIP-1193 provider: starts on another chain, honours the switch, signs with a fixed signature.
 await p.addInitScript(({wallet})=>{let chain='0x1';window.__wallet={requests:[]};window.ethereum={isFake:true,async request({method,params}){window.__wallet.requests.push({method,params});
   if(method==='eth_requestAccounts')return [wallet.toUpperCase().replace('0X','0x')];if(method==='eth_chainId')return chain;if(method==='wallet_switchEthereumChain'){chain='0x1237';return null;}
   if(method==='personal_sign')return '0x'+'ab'.repeat(64)+'1b';throw Object.assign(new Error('unsupported'),{code:-32601});}};},{wallet});
 await p.route('**/*',async route=>{
  const url=new URL(route.request().url()),req=route.request();if(url.host!=='stocks.test')return route.abort();
  if(url.pathname.startsWith('/api/account/')){calls.push({path:url.pathname,method:req.method(),body:req.postDataJSON?.()??null});
   if(url.pathname==='/api/account/config')return route.fulfill({json:config()});
   if(url.pathname==='/api/account/me')return signedIn?route.fulfill({json:{participant}}):route.fulfill({status:401,json:{error:'not signed in'}});
   if(url.pathname==='/api/account/challenge'){const body=req.postDataJSON();if(body.address!==wallet&&body.address!=='0x'+'cd'.repeat(20))return route.fulfill({status:400,json:{error:'address must be a 20-byte hex address'}});return route.fulfill({json:{nonce,message:message.replace(wallet,body.address),expires_at:now+300}});}
   if(url.pathname==='/api/account/privy'){const body=req.postDataJSON();if(!privy)return route.fulfill({status:503,json:{error:'Privy sign-in is not configured'}});if(body.identity_token!=='fake.jwt.token')return route.fulfill({status:401,json:{error:'identity token signature is invalid'}});signedIn=true;return route.fulfill({json:{participant:{...participant,wallet:'0x'+'cd'.repeat(20),method:'privy',provider:'privy',has_email:true},wallet:{address:'0x'+'cd'.repeat(20),embedded:true}}});}
   if(url.pathname==='/api/account/verify'){const body=req.postDataJSON();if(body.nonce!==nonce||body.address!==wallet||!/^0x[0-9a-f]{130}$/.test(body.signature)||body.method!=='injected')return route.fulfill({status:400,json:{error:'bad verify body'}});signedIn=true;return route.fulfill({json:{participant},headers:{'set-cookie':'rht_session=x; Path=/; HttpOnly'}});}
   if(url.pathname==='/api/account/logout'){signedIn=false;return route.fulfill({json:{ok:true}});}
   if(url.pathname==='/api/account/balances')return signedIn?route.fulfill({json:{schema:'account-balances/v1',wallet,probe:'live',checked:196,errors:0,as_of:now,note:'Read-only balanceOf.',assets:[{token:'0x'+'1'.repeat(40),symbol:'AAPL',name:'Apple • Robinhood Token',kind:'stock',balance:1.5},{token:'0x'+'2'.repeat(40),symbol:'USDG',name:null,kind:'watched',balance:0.00012345}]}}):route.fulfill({status:401,json:{error:'not signed in'}});
   return route.fulfill({status:404,json:{error:'not found'}});}
  if(url.pathname==='/account-privy.js'){bundleRequests+=1;}
  if(url.pathname==='/account-privy.js')return privy?route.fulfill({body:fakeSurface,contentType:'text/javascript'}):route.abort();
  const path=url.pathname==='/account'?'account.html':url.pathname.slice(1);
  if(!['account.html','account.js','account.css','stocks.css','win98.css','shell.js'].includes(path))return route.abort();
  return route.fulfill({body:await readFile(new URL(path,root)),contentType:path.endsWith('.js')?'text/javascript':path.endsWith('.css')?'text/css':'text/html'});
 });
 await p.goto('http://stocks.test/account');
 await p.waitForFunction(()=>!document.querySelector('#account-signed-out').hidden);
 assert.match(await p.locator('#account-status').innerText(),/Not signed in/);
 assert.match(await p.locator('#account-email-note').innerText(),/opens when a wallet provider is configured/,'email sign-up is gated by server config, not faked');
 assert.equal(await p.locator('#account-privy').isHidden(),true,'no Privy surface without a provider');
 assert.match(await p.locator('#account-participants').innerText(),/41 participants/);
 assert.match(await p.locator('#account-signed-out').evaluate(el=>el.textContent),/cannot spend, approve, or transfer/i,'the page says what a sign-in cannot do');
 // connect: chain switch attempted, challenge for the lowercased address, the exact server message signed, verify posted
 await p.locator('#account-connect').click();
 await p.waitForFunction(()=>!document.querySelector('#account-signed-in').hidden);
 const requests=await p.evaluate(()=>window.__wallet.requests);
 assert.deepEqual(requests.map(r=>r.method),['eth_requestAccounts','eth_chainId','wallet_switchEthereumChain','personal_sign'],'wallet call sequence');
 assert.deepEqual(requests[3].params,[message,wallet],'the wallet signs the server-authored message verbatim, for the lowercased address');
 assert.deepEqual(calls.filter(c=>c.method==='POST').map(c=>c.path),['/api/account/challenge','/api/account/verify']);
 assert.equal(calls.find(c=>c.path==='/api/account/verify').body.nonce,nonce);
 assert.equal(await p.locator('#account-chain-note').innerText(),'','on the right chain there is no chain notice');
 assert.equal(await p.locator('#account-address').innerText(),wallet);assert.match(await p.locator('#account-method').innerText(),/Wallet extension/);
 assert.equal(await p.locator('#account-explorer').getAttribute('href'),`https://robinhoodchain.blockscout.com/address/${wallet}`);
 await p.waitForFunction(()=>document.querySelectorAll('#account-balances-body tr').length===2);
 const balances=await p.locator('#account-balances-body').innerText();assert.match(balances,/AAPL · Apple[\s\S]*Official stock token\s+1\.5/);assert.match(balances,/USDG[\s\S]*Watched asset\s+0\.00012345/);
 assert.match(await p.locator('#account-balances-note').innerText(),/2 assets held of 196 checked/);
 assert.equal(await p.locator('#account-balances-body a').first().getAttribute('href'),'/verify/0x'+'1'.repeat(40));
 // session restore, sign out
 await p.reload();await p.waitForFunction(()=>!document.querySelector('#account-signed-in').hidden);
 assert.match(await p.locator('#account-status').innerText(),/Signed in as 0xabab…abab/);
 await p.locator('#account-signout').click();await p.waitForFunction(()=>!document.querySelector('#account-signed-out').hidden);
 assert.equal(calls.filter(c=>c.path==='/api/account/logout').length,1);
 // rejected signature, then no extension at all, then sign-in unavailable
 await p.evaluate(()=>{const o=window.ethereum.request.bind(window.ethereum);window.ethereum.request=async a=>{if(a.method==='personal_sign')throw Object.assign(new Error('User rejected'),{code:4001});return o(a);};});
 await p.locator('#account-connect').click();await p.waitForFunction(()=>!document.querySelector('#account-message').hidden);
 assert.match(await p.locator('#account-message').innerText(),/rejected the request/);assert.equal(await p.locator('#account-signed-in').isHidden(),true);
 await p.evaluate(()=>{delete window.ethereum;});await p.locator('#account-connect').click();
 assert.match(await p.locator('#account-message').innerText(),/No wallet extension/);
 signInAvailable=false;await p.reload();await p.waitForFunction(()=>/unavailable/.test(document.querySelector('#account-status').textContent));
 assert.equal(await p.locator('#account-connect').isDisabled(),true,'no connect button while the server cannot verify signatures');
 signInAvailable=true;
 // Privy enabled: its surface replaces the hand-made cards, receives the app id and chain, and its login creates the server session
 // The bundle is heavy: the page waits for the user's click before importing it, then Privy's own login button is pressed for them.
 privy=true;signedIn=false;bundleRequests=0;await p.reload();await p.waitForFunction(()=>!document.querySelector('#account-privy').hidden&&document.querySelector('#account-privy-open'));
 assert.equal(await p.locator('#account-cards').isHidden(),true,'the extension and email cards give way to the Privy login button');
 assert.equal(bundleRequests,0,'the Privy bundle is not requested until the user asks to log in');
 await p.locator('#account-privy-open').click();await p.waitForFunction(()=>!document.querySelector('#account-signed-in').hidden);
 assert.equal(bundleRequests,1,'clicking log in loads the bundle once');
 assert.deepEqual(await p.evaluate(()=>[window.__privy.appId,window.__privy.chain.chain_id,window.__privy.chain.rpc_url]),['app123456789',4663,'https://rpc.example/4663'],'the surface gets the app id and the chain with its RPC');
 assert.equal(calls.filter(c=>c.path==='/api/account/privy').length,1);assert.equal(calls.find(c=>c.path==='/api/account/privy').body.identity_token,'fake.jwt.token');
 assert.equal(await p.locator('#account-address').innerText(),'0x'+'cd'.repeat(20));assert.match(await p.locator('#account-method').innerText(),/Email wallet via privy/);
 assert.equal(await p.locator('#account-signout').isHidden(),true,'Privy owns the log-out button while it runs the session');
 await p.locator('#fake-privy-logout').click();await p.waitForFunction(()=>!document.querySelector('#account-signed-out').hidden);
 assert.equal(calls.filter(c=>c.path==='/api/account/logout').length,2,'Privy log-out also clears the server session');
 assert.equal(await p.locator('#account-privy').isHidden(),false,'the Privy surface stays after log-out');
 privy=false;signedIn=false;
 await p.setViewportSize({width:390,height:844});await p.reload();await p.waitForFunction(()=>!document.querySelector('#account-signed-out').hidden);
 assert.ok(await p.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth+1),'no horizontal overflow on mobile');
 assert.deepEqual(errors,[]);
 console.log('account UI: config-gated email card, injected sign-in with chain switch and verbatim message signing, balances, session restore, sign-out, rejection, missing extension, unavailable server and mobile passed');
}finally{await b.close();}
