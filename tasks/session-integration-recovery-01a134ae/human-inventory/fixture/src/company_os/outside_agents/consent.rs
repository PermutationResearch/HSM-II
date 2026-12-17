use super::*;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RequestBody {
    client_id: String,
    #[serde(default)]
    client_name: Option<String>,
    redirect_uri: String,
    code_challenge: String,
    state: String,
    resource: String,
    device_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    decision: String,
    #[serde(default = "default_mode")]
    mode: String,
    project_ids: Option<Vec<String>>,
}
fn default_mode() -> String {
    "read_only".into()
}
fn request_json(row: &PgRow) -> Value {
    json!({"request_id":row.get::<Uuid,_>("id"),"client_id":row.get::<String,_>("client_id"),"client_name":row.get::<String,_>("client_name"),"redirect_uri":row.get::<String,_>("redirect_uri"),"resource":row.get::<String,_>("resource"),"device_id":row.get::<String,_>("device_id"),"status":row.get::<String,_>("status"),"expires_at":row.get::<String,_>("expires_at")})
}
pub(super) async fn configuration(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult {
    let result = async {
        let mut tx = begin(&st, company).await?;
        authenticate(&mut tx, company, &headers).await?;
        commit(tx).await?;
        Ok(Json(
            json!({"mcp_url":configured_resource(company),"management_url":management_url(company)}),
        ))
    }
    .await;
    finish(&st, company, result).await
}
pub(super) async fn list(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult {
    let result=async {
        let mut tx=begin(&st,company).await?;
        human(&mut tx,company,&headers).await?;
        let grants=sqlx::query(&format!("SELECT {GRANT_COLUMNS} FROM company_outside_agent_grants WHERE company_id=$1 ORDER BY created_at DESC LIMIT 500"))
            .bind(company).fetch_all(&mut *tx).await.map_err(|e|db_err("outside agent list grants",e))?;
        let requests=sqlx::query("SELECT id,client_id,client_name,redirect_uri,resource,device_id,status,expires_at::text FROM company_outside_agent_requests WHERE company_id=$1 AND status='pending' AND expires_at>clock_timestamp() ORDER BY created_at DESC LIMIT 100")
            .bind(company).fetch_all(&mut *tx).await.map_err(|e|db_err("outside agent list requests",e))?;
        commit(tx).await?;
        Ok(Json(json!({"mcp_url":configured_resource(company),"management_url":management_url(company),"grants":grants.iter().map(grant_json).collect::<Vec<_>>(),"requests":requests.iter().map(request_json).collect::<Vec<_>>()})))
    }.await;
    finish(&st, company, result).await
}
pub(super) async fn request(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RequestBody>,
) -> ApiResult {
    let result=async {
        require_resource(&body.resource,company)?;
        if !safe_callback_url(&body.redirect_uri)||!bounded(&body.state,1024)||!bounded(&body.device_id,256)
            ||body.code_challenge.len()!=43||!body.code_challenge.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-".contains(&b))
            ||body.client_name.as_ref().is_some_and(|s|!bounded(s,128)){return Err(invalid())}
        let mut tx=begin(&st,company).await?;
        let (identity,actor)=bridge(&mut tx,company,&headers).await?;
        let client=clients::lookup(&mut tx,company,&identity,&body.client_id).await?;
        if !client.get::<Vec<String>,_>("redirect_uris").contains(&body.redirect_uri){return Err(error(StatusCode::BAD_REQUEST,"invalid_redirect_uri"))}
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))").bind(format!("outside-agent-requests:{company}"))
            .execute(&mut *tx).await.map_err(|e|db_err("outside agent request lock",e))?;
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM company_outside_agent_requests WHERE company_id=$1 AND bridge_identity=$2 AND status='pending' AND expires_at>clock_timestamp()")
            .bind(company).bind(&identity).fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent pending count",e))?;
        if count>=100{return Err(error(StatusCode::TOO_MANY_REQUESTS,"request_limit_reached"))}
        let id:Uuid=sqlx::query_scalar("INSERT INTO company_outside_agent_requests(company_id,bridge_identity,client_id,client_name,redirect_uri,code_challenge,state,resource,device_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id")
            .bind(company).bind(identity).bind(body.client_id).bind(client.get::<String,_>("client_name")).bind(body.redirect_uri).bind(body.code_challenge).bind(body.state).bind(body.resource).bind(body.device_id)
            .fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent request",e))?;
        receipt(&mut tx,company,&actor,"outside_agent_consent_requested",id,json!({})).await?;
        commit(tx).await?;Ok(Json(json!({"request_id":id})))
    }.await;
    finish(&st, company, result).await
}
pub(super) async fn preview(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> ApiResult {
    let result=async {
        let mut tx=begin(&st,company).await?;
        human(&mut tx,company,&headers).await?;
        let row=sqlx::query("SELECT id,client_id,client_name,redirect_uri,resource,device_id,status,expires_at::text FROM company_outside_agent_requests WHERE company_id=$1 AND id=$2 AND expires_at>clock_timestamp()")
            .bind(company).bind(id).fetch_optional(&mut *tx).await.map_err(|e|db_err("outside agent preview",e))?.ok_or_else(||error(StatusCode::NOT_FOUND,"request_not_found"))?;
        commit(tx).await?;Ok(Json(request_json(&row)))
    }.await;
    finish(&st, company, result).await
}
pub(super) async fn decide(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Decision>,
) -> ApiResult {
    let result=async {
        if !matches!(body.decision.as_str(),"approve"|"deny")||!matches!(body.mode.as_str(),"read_only"|"manage_chats")
            ||body.project_ids.as_ref().is_some_and(|ids|ids.len()>100||!ids.iter().all(|p|bounded(p,128))){return Err(invalid())}
        let mut tx=begin(&st,company).await?;
        let (actor,root)=human(&mut tx,company,&headers).await?;
        let row=sqlx::query("SELECT * FROM company_outside_agent_requests WHERE company_id=$1 AND id=$2 AND status='pending' AND expires_at>clock_timestamp() FOR UPDATE")
            .bind(company).bind(id).fetch_optional(&mut *tx).await.map_err(|e|db_err("outside agent decision request",e))?.ok_or_else(||error(StatusCode::CONFLICT,"request_not_pending"))?;
        require_resource(&row.get::<String,_>("resource"),company)?;
        let mut redirect=url::Url::parse(&row.get::<String,_>("redirect_uri")).map_err(|_|invalid())?;
        if body.decision=="deny" {
            sqlx::query("UPDATE company_outside_agent_requests SET status='denied' WHERE company_id=$1 AND id=$2").bind(company).bind(id).execute(&mut *tx).await.map_err(|e|db_err("outside agent deny",e))?;
            redirect.query_pairs_mut().append_pair("error","access_denied");
            receipt(&mut tx,company,&actor,"outside_agent_consent_denied",id,json!({})).await?;
        } else {
            let grant:Uuid=sqlx::query_scalar("INSERT INTO company_outside_agent_grants(company_id,request_id,bridge_identity,client_id,client_name,resource,device_id,mode,project_ids,membership_id,membership_version,device_authorization_id,device_authorization_version,human_identity_epoch,human_device_epoch) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) RETURNING id")
                .bind(company).bind(id).bind(row.get::<String,_>("bridge_identity")).bind(row.get::<String,_>("client_id")).bind(row.get::<String,_>("client_name")).bind(row.get::<String,_>("resource")).bind(row.get::<String,_>("device_id")).bind(&body.mode).bind(&body.project_ids)
                .bind(root.get::<Uuid,_>("membership_id")).bind(root.get::<i64,_>("membership_version")).bind(root.get::<Uuid,_>("authorization_id")).bind(root.get::<i64,_>("authorization_version")).bind(root.get::<i64,_>("human_identity_epoch")).bind(root.get::<i64,_>("human_device_epoch"))
                .fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent grant issue",e))?;
            let code=mint_principal_token();
            sqlx::query("UPDATE company_outside_agent_requests SET status='approved',grant_id=$3,code_hash=$4 WHERE company_id=$1 AND id=$2")
                .bind(company).bind(id).bind(grant).bind(hash_principal_token(&code)).execute(&mut *tx).await.map_err(|e|db_err("outside agent approve",e))?;
            redirect.query_pairs_mut().append_pair("code",&code);
            receipt(&mut tx,company,&actor,"outside_agent_consent_approved",grant,json!({"request_id":id,"mode":body.mode,"project_count":body.project_ids.as_ref().map(Vec::len)})).await?;
        }
        redirect.query_pairs_mut().append_pair("state",&row.get::<String,_>("state"));
        commit(tx).await?;Ok(Json(json!({"redirect_to":redirect.as_str()})))
    }.await;
    finish(&st, company, result).await
}
pub(super) async fn revoke(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> ApiResult {
    let result=async {
        let mut tx=begin(&st,company).await?;
        let (actor,_)=human(&mut tx,company,&headers).await?;
        let changed=sqlx::query("UPDATE company_outside_agent_grants SET revoked_at=coalesce(revoked_at,clock_timestamp()) WHERE company_id=$1 AND id=$2")
            .bind(company).bind(id).execute(&mut *tx).await.map_err(|e|db_err("outside agent revoke",e))?;
        if changed.rows_affected()==0{return Err(error(StatusCode::NOT_FOUND,"grant_not_found"))}
        receipt(&mut tx,company,&actor,"outside_agent_grant_revoked",id,json!({})).await?;
        commit(tx).await?;Ok(Json(json!({"ok":true})))
    }.await;
    finish(&st, company, result).await
}
