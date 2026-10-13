// Wallet sign-in. Injected extensions (EIP-1193) sign a server-authored EIP-4361
// message; an embedded email wallet, once a provider is configured, signs the
// same message through the same verify route. Nothing here builds transactions.
const $=id=>document.getElementById(id);
const CHAIN_HEX='0x1237';// 4663
const status=$('account-status'),message=$('account-message'),signedOut=$('account-signed-out'),signedIn=$('account-signed-in');
let config=null,privyHandle=null,privyLoading=null,privyFailed=false;
const privyEnabled=()=>Boolean(config?.email_wallets?.enabled&&config.email_wallets.script);
const usesPrivy=p=>['email','privy'].includes(p?.method);
const api=async(path,init={})=>{const r=await fetch(path,{cache:'no-store',credentials:'same-origin',signal:AbortSignal.timeout(15000),...init,headers:{'content-type':'application/json',...(init.headers||{})}});let body=null;try{body=await r.json();}catch{}if(!r.ok)throw Object.assign(new Error(body?.error||`Request failed (${r.status})`),{status:r.status});return body;};
const fail=text=>{message.hidden=false;message.textContent=text;};
const clear=()=>{message.hidden=true;message.textContent='';};
const short=a=>`${a.slice(0,6)}…${a.slice(-4)}`;
const when=s=>Number.isFinite(s)?window.desktopPreferences.formatDate(s*1000):'—';
const amount=v=>Number.isFinite(v)?v.toLocaleString('en-US',{maximumFractionDigits:v<1?8:4}):'—';
function showSignedOut(){signedIn.hidden=true;signedOut.hidden=false;if(privyEnabled()&&!privyFailed){$('account-privy').hidden=false;$('account-cards').hidden=true;}status.textContent=config?.sign_in==='available'?'Not signed in.':`Sign-in is unavailable: ${config?.sign_in_note||'server not ready'}.`;$('account-connect').disabled=config?.sign_in!=='available';}
function showSignedIn(p){signedOut.hidden=true;signedIn.hidden=false;$('account-signout').hidden=Boolean(privyHandle)||(usesPrivy(p)&&privyEnabled()&&!privyFailed);status.textContent=`Signed in as ${short(p.wallet)}.`;
  $('account-address').textContent=p.wallet;$('account-explorer').href=`${config?.chain?.explorer||'https://robinhoodchain.blockscout.com'}/address/${p.wallet}`;
  $('account-since').textContent=when(p.first_seen);$('account-logins').textContent=String(p.logins);$('account-method').textContent=usesPrivy(p)?`Email wallet${p.provider?` via ${p.provider}`:''}`:'Wallet extension';
  // Privy owns log-out for email-wallet sessions, so it is loaded (in the background) only for those.
  $('account-privy').hidden=!privyHandle;if(usesPrivy(p)&&privyEnabled()&&!privyHandle&&!privyFailed)void mountPrivy();
  void loadBalances();}
async function loadBalances(){const body=$('account-balances-body'),note=$('account-balances-note');body.replaceChildren();note.textContent='Reading balances…';
  try{const b=await api('/api/account/balances');note.textContent=b.probe==='live'?`${b.assets.length} assets held of ${b.checked} checked${b.errors?` · ${b.errors} reads failed`:''} · as of ${when(b.as_of)}. ${b.note}`:b.note;
    if(!b.assets.length){const tr=document.createElement('tr'),td=document.createElement('td');td.colSpan=4;td.className='stock-empty';td.textContent=b.probe==='live'?'No platform token, watched asset or official stock token in this wallet yet.':'Balances unavailable.';tr.append(td);body.append(tr);return;}
    for(const a of b.assets){const tr=document.createElement('tr');const cells=[[a.symbol+(a.name?` · ${a.name}`:''),''],[{platform:'Platform token',watched:'Watched asset',stock:'Official stock token'}[a.kind]||a.kind,''],[amount(a.balance),'num']];
      for(const [text,cls] of cells){const td=document.createElement('td');td.textContent=text;if(cls)td.className=cls;tr.append(td);}
      const td=document.createElement('td'),link=document.createElement('a');link.textContent=short(a.token);link.href=`/verify/${a.token}`;link.title=a.token;td.append(link);tr.append(td);body.append(tr);}
  }catch(error){note.textContent=`Balances could not be read: ${error.message}`;}}
async function ensureChain(provider){try{const current=await provider.request({method:'eth_chainId'});if(String(current).toLowerCase()===CHAIN_HEX)return true;
    try{await provider.request({method:'wallet_switchEthereumChain',params:[{chainId:CHAIN_HEX}]});return true;}
    catch(switchError){if(switchError?.code===4902&&config?.chain?.rpc_url){await provider.request({method:'wallet_addEthereumChain',params:[{chainId:CHAIN_HEX,chainName:'Robinhood Chain',rpcUrls:[config.chain.rpc_url],nativeCurrency:{name:'Ether',symbol:'ETH',decimals:18},blockExplorerUrls:[config.chain.explorer]}]});return true;}return false;}
  }catch{return false;}}
async function connect(){clear();const provider=window.ethereum;if(!provider?.request){fail('No wallet extension was found in this browser. Install MetaMask or Rabby, or wait for email sign-up.');return;}
  const button=$('account-connect');button.disabled=true;button.textContent='Waiting for your wallet…';
  try{const accounts=await provider.request({method:'eth_requestAccounts'});const address=String(accounts?.[0]||'').toLowerCase();if(!/^0x[0-9a-f]{40}$/.test(address))throw new Error('The wallet returned no account.');
    const onChain=await ensureChain(provider);$('account-chain-note').textContent=onChain?'':'Your wallet is on another chain. Sign-in still works; switch to Robinhood Chain (4663) to transact.';
    const challenge=await api('/api/account/challenge',{method:'POST',body:JSON.stringify({address})});
    const signature=await provider.request({method:'personal_sign',params:[challenge.message,address]});
    const result=await api('/api/account/verify',{method:'POST',body:JSON.stringify({address,signature,nonce:challenge.nonce,method:'injected'})});
    showSignedIn(result.participant);}
  catch(error){fail(error?.code===4001?'You rejected the request in your wallet.':error.message||'Sign-in failed.');}
  finally{button.disabled=config?.sign_in!=='available';button.textContent='Connect wallet';}}
// Privy: its modal handles email, social and wallet login and creates the embedded wallet; the identity token is
// exchanged with this server for the participant session, so the registry, balances and sign-out are the same.
// The bundle is several MB, so it is imported only when the user asks to log in with it (or when an existing
// email-wallet session needs Privy's log-out); the session check and the wallet-extension flow never wait on it.
const OPEN_LABEL='Log in or sign up';
function openPrivyLogin(root){// the user already asked to log in: press Privy's own button once it renders
  const find=()=>[...root.querySelectorAll('button')].find(b=>b.textContent.trim()===OPEN_LABEL);
  const ready=find();if(ready){ready.click();return;}
  const observer=new MutationObserver(()=>{const button=find();if(button){observer.disconnect();button.click();}});
  observer.observe(root,{childList:true,subtree:true});setTimeout(()=>observer.disconnect(),30000);}
function mountPrivy({login=false}={}){
  if(privyHandle)return Promise.resolve(true);
  if(privyLoading)return privyLoading;
  const host=$('account-privy'),root=$('account-privy-root'),open=$('account-privy-open');
  open.disabled=true;open.textContent='Loading login…';
  privyLoading=(async()=>{
    try{const mod=await import(config.email_wallets.script);root.replaceChildren();
      privyHandle=mod.mount(root,config,{onSession:p=>{clear();showSignedIn(p);},onSignedOut:()=>{void api('/api/account/logout',{method:'POST',body:'{}'}).catch(()=>{});showSignedOut();}});
      host.hidden=false;$('account-cards').hidden=true;if(!signedIn.hidden)$('account-signout').hidden=true;
      if(login)openPrivyLogin(root);return true;}
    catch(error){privyFailed=true;if(!open.isConnected)root.replaceChildren(open);open.disabled=false;open.textContent=OPEN_LABEL;$('account-cards').hidden=false;fail(`The Privy login could not be loaded: ${error.message}`);return false;}
    finally{privyLoading=null;}})();
  return privyLoading;}
async function signOut(){clear();try{await api('/api/account/logout',{method:'POST',body:'{}'});}catch{}showSignedOut();}
async function init(){
  // Ask for the session at the same time as the config: neither waits for the other or for the Privy bundle.
  const session=api('/api/account/me').then(me=>({me}),error=>({error}));
  try{config=await api('/api/account/config');$('account-email-note').textContent=config.email_wallets?.note||'Email wallet sign-up is not configured.';
    $('account-participants').textContent=`${config.participants.participants.toLocaleString('en-US')} participants have signed in so far, ${config.participants.email_wallets.toLocaleString('en-US')} with email wallets. ${config.sign_in_note||''}`;
    const {me,error}=await session;
    if(me)showSignedIn(me.participant);else if(error.status===401)showSignedOut();else{showSignedOut();fail(error.message);}}
  catch(error){status.textContent='The account service is unavailable.';fail(error.message);}}
$('account-privy-open').addEventListener('click',()=>void mountPrivy({login:true}));
$('account-connect').addEventListener('click',()=>void connect());
$('account-signout').addEventListener('click',()=>void signOut());
$('account-refresh').addEventListener('click',()=>void loadBalances());
window.addEventListener('desktop-preferences-change',()=>{if(!signedIn.hidden)void loadBalances();});
void init();
