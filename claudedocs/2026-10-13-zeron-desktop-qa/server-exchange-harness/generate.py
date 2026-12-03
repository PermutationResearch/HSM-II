from pathlib import Path
import hashlib,json,re
root=Path('/Users/cno/hyper-stigmergic-morphogenesisII')
out=Path('/tmp/zeron-desktop-agent-harness')
manifest=[]
def function(path,name):
 s=(root/path).read_text(); pos=re.search(r'fn '+name+r'(?:<|\()',s).start(); start=s.rfind('\n',0,pos)+1; end=s.index('\n}',pos)+2
 piece=s[start:end];manifest.append({'path':str(root/path),'function':name,'sha256':hashlib.sha256(piece.encode()).hexdigest()});return piece
human='src/company_os/human_access/mod.rs'
helpers='src/company_os/http_helpers.rs'
worker='src/company_os/http_worker.rs'
gov='src/company_os/work_package_governance.rs'
pieces=['#![allow(dead_code,unused_imports)]\nmod console { #[derive(Clone)] pub struct ConsoleState { pub company_db:Option<sqlx::PgPool> } impl ConsoleState { pub fn new(_:std::path::PathBuf, company_db:Option<sqlx::PgPool>)->Self { Self {company_db} } } }\nmod company_os { use axum::{http::StatusCode,Json}; use serde_json::{json,Value}; use sqlx::PgPool; use uuid::Uuid;']
for n in ['no_db','not_found','db_err','verify_company']:pieces.append(function(helpers,n))
pieces.append('const MODEL_DRIVEN_DECIDER_REFUSAL:&str="approvals are decided by people";\nmod http_worker { use crate::console::ConsoleState; use axum::{http::StatusCode,Json}; use serde_json::{json,Value}; use uuid::Uuid;')
for n in ['dispatch_refusal_reason','record_governance_refusal']:pieces.append(function(worker,n))
pieces.append('}\nmod work_package_governance { pub const SCOPE_TASKS:&str="company_os:tasks";')
for n in ['hash_principal_token','mint_principal_token']:pieces.append(function(gov,n))
pieces.append('}\nmod human_access { use axum::{extract::{State,Path},http::{HeaderMap,StatusCode},Json,Router,routing::post}; use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _}; use chrono::Utc; use ed25519_dalek::{Signature,Verifier,VerifyingKey}; use serde_json::{json,Value}; use sha2::{Digest,Sha256}; use sqlx::{Postgres,Row,Transaction}; use uuid::Uuid; use crate::console::ConsoleState; use super::{no_db,db_err,verify_company}; use super::work_package_governance::{hash_principal_token,mint_principal_token};')
s=(root/human).read_text()
a=s.index('const DEVICE_ID_HEADER');b=s.index('\nconst PATH_MEMBERSHIPS',a);pieces.append(s[a:b])
a=s.index('#[derive(Clone, Debug)]\nstruct DevicePrincipal');b=s.index('\n#[derive',a+2);pieces.append(s[a:b])
for n in ['error','body_digest','header_text','canonical_device_proof','verify_device_request_tx']:pieces.append(function(human,n))
pieces.append('#[path="'+str(root/'src/company_os/human_access/desktop_agent.rs')+'"] mod desktop_agent;')
pieces.append('fn router()->Router<ConsoleState> { Router::new() ROUTE_ENTRY }\n}}')
s='\n'.join(pieces)
route='.route("/api/company/companies/:company_id/human-access/desktop-agent-exchange", post(desktop_agent::exchange_desktop_agent))'
(out/'green.rs').write_text(s.replace('ROUTE_ENTRY',route))
(out/'red.rs').write_text(s.replace('ROUTE_ENTRY',''))
(out/'source-manifest.json').write_text(json.dumps(manifest,indent=2)+'\n')
link=out/'migrations'
if not link.exists():link.symlink_to(root/'migrations',target_is_directory=True)
(out/'Cargo.toml').write_text('[package]\nname="zeron-desktop-agent-harness"\nversion="0.0.0"\nedition="2021"\n')
print('Generated source-derived harness:',len(manifest),'exact production helper functions')
