use super::*;
#[derive(Deserialize)]
#[serde(tag = "grant_type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Exchange {
    AuthorizationCode {
        code: String,
        client_id: String,
        redirect_uri: String,
        code_verifier: String,
        resource: String,
    },
    RefreshToken {
        refresh_token: String,
        client_id: String,
        resource: String,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TokenBody {
    token: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ActionBody {
    token: String,
    tool: String,
    outcome: String,
    action_id: Option<Uuid>,
}
fn verify_pkce(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        && URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge
}
pub(super) async fn exchange(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<Exchange>,
) -> ApiResult {
    let result=async {
        let mut tx=begin(&st,company).await?;
        let (identity,actor)=bridge(&mut tx,company,&headers).await?;
        let grant=match body {
            Exchange::AuthorizationCode{code,client_id,redirect_uri,code_verifier,resource}=>{
                require_resource(&resource,company)?;
                if !bounded(&code,128)||!bounded(&client_id,2048)||!safe_callback_url(&redirect_uri){return Err(invalid_grant())}
                let request=sqlx::query("SELECT id,grant_id,code_challenge FROM company_outside_agent_requests WHERE company_id=$1 AND bridge_identity=$2 AND code_hash=$3 AND status='approved' AND code_consumed_at IS NULL AND expires_at>clock_timestamp() AND client_id=$4 AND redirect_uri=$5 AND resource=$6 FOR UPDATE")
                    .bind(company).bind(&identity).bind(hash_principal_token(&code)).bind(&client_id).bind(redirect_uri).bind(resource)
                    .fetch_optional(&mut *tx).await.map_err(|e|db_err("outside agent code exchange",e))?.ok_or_else(invalid_grant)?;
                if !verify_pkce(&code_verifier,&request.get::<String,_>("code_challenge")){return Err(invalid_grant())}
                let grant=live_grant(&mut tx,company,request.get("grant_id"),&identity).await?;
                sqlx::query("UPDATE company_outside_agent_requests SET code_consumed_at=clock_timestamp() WHERE company_id=$1 AND id=$2")
                    .bind(company).bind(request.get::<Uuid,_>("id")).execute(&mut *tx).await.map_err(|e|db_err("outside agent consume code",e))?;
                grant
            },
            Exchange::RefreshToken{refresh_token,client_id,resource}=>{
                require_resource(&resource,company)?;
                if !bounded(&refresh_token,128)||!bounded(&client_id,2048){return Err(invalid_grant())}
                let digest=hash_principal_token(&refresh_token);
                let id:Uuid=sqlx::query_scalar("SELECT grant_id FROM company_outside_agent_credentials WHERE company_id=$1 AND token_hash=$2 AND kind='refresh' AND consumed_at IS NULL AND expires_at>clock_timestamp() FOR UPDATE")
                    .bind(company).bind(&digest).fetch_optional(&mut *tx).await.map_err(|e|db_err("outside agent refresh lookup",e))?.ok_or_else(invalid_grant)?;
                let grant=live_grant(&mut tx,company,id,&identity).await?;
                if grant.get::<String,_>("client_id")!=client_id||grant.get::<String,_>("resource")!=resource{return Err(invalid_grant())}
                sqlx::query("UPDATE company_outside_agent_credentials SET consumed_at=clock_timestamp() WHERE company_id=$1 AND token_hash=$2")
                    .bind(company).bind(digest).execute(&mut *tx).await.map_err(|e|db_err("outside agent refresh consume",e))?;
                grant
            }
        };
        let id:Uuid=grant.get("id");
        let access=mint_principal_token();let refresh=mint_principal_token();
        sqlx::query("INSERT INTO company_outside_agent_credentials(token_hash,company_id,grant_id,kind,expires_at) VALUES($1,$2,$3,'access',LEAST(clock_timestamp()+interval '1 hour',$5::timestamptz)),($4,$2,$3,'refresh',$5::timestamptz)")
            .bind(hash_principal_token(&access)).bind(company).bind(id).bind(hash_principal_token(&refresh)).bind(grant.get::<String,_>("expires_at"))
            .execute(&mut *tx).await.map_err(|e|db_err("outside agent credentials issue",e))?;
        let expires:i64=sqlx::query_scalar("SELECT greatest(0,floor(extract(epoch FROM expires_at-clock_timestamp())))::bigint FROM company_outside_agent_credentials WHERE company_id=$1 AND token_hash=$2")
            .bind(company).bind(hash_principal_token(&access)).fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent credential expiry",e))?;
        receipt(&mut tx,company,&actor,"outside_agent_credentials_issued",id,json!({})).await?;
        let scope=if grant.get::<String,_>("mode")=="manage_chats"{"company_os:mcp:read company_os:mcp:write"}else{"company_os:mcp:read"};
        commit(tx).await?;
        Ok(Json(json!({"access_token":access,"refresh_token":refresh,"token_type":"Bearer","expires_in":expires,"scope":scope})))
    }.await;
    finish(&st, company, result).await
}
async fn access_grant(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    identity: &str,
    token: &str,
) -> Result<PgRow, ApiError> {
    if !bounded(token, 128) {
        return Err(invalid_grant());
    }
    let id:Uuid=sqlx::query_scalar("SELECT grant_id FROM company_outside_agent_credentials WHERE company_id=$1 AND token_hash=$2 AND kind='access' AND consumed_at IS NULL AND expires_at>clock_timestamp()")
        .bind(company).bind(hash_principal_token(token)).fetch_optional(&mut **tx).await.map_err(|e|db_err("outside agent access lookup",e))?.ok_or_else(invalid_grant)?;
    live_grant(tx, company, id, identity).await
}
pub(super) async fn introspect(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TokenBody>,
) -> ApiResult {
    let result = async {
        let mut tx = begin(&st, company).await?;
        let (identity, _) = bridge(&mut tx, company, &headers).await?;
        let grant = match access_grant(&mut tx, company, &identity, &body.token).await {
            Ok(grant) => Some(grant),
            Err((status, _)) if status == StatusCode::BAD_REQUEST => None,
            Err(e) => return Err(e),
        };
        commit(tx).await?;
        Ok(Json(
            grant
                .map(|g| json!({"active":true,"grant":grant_json(&g)}))
                .unwrap_or_else(|| json!({"active":false})),
        ))
    }
    .await;
    finish(&st, company, result).await
}
fn tool_allowed(tool: &str, mode: &str) -> bool {
    matches!(
        tool,
        "list_devices"
            | "list_projects"
            | "list_harnesses"
            | "list_models"
            | "list_chats"
            | "get_chat"
            | "read_chat"
            | "wait_for_turn"
    ) || (mode == "manage_chats"
        && matches!(
            tool,
            "create_chat" | "send_message" | "interrupt_chat" | "archive_chat"
        ))
}
pub(super) async fn action(
    State(st): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ActionBody>,
) -> ApiResult {
    let result=async {
        if !matches!(body.outcome.as_str(),"authorized"|"succeeded"|"failed")||!bounded(&body.tool,64)
            ||(body.outcome=="authorized")!=body.action_id.is_none(){return Err(invalid())}
        let mut tx=begin(&st,company).await?;
        let (identity,actor)=bridge(&mut tx,company,&headers).await?;
        let grant=access_grant(&mut tx,company,&identity,&body.token).await?;
        if !tool_allowed(&body.tool,&grant.get::<String,_>("mode")){return Err(error(StatusCode::FORBIDDEN,"outside_agent_tool_denied"))}
        let grant_id:Uuid=grant.get("id");
        let id=if let Some(id)=body.action_id{
            let settled=sqlx::query("UPDATE company_outside_agent_actions SET outcome=$5,settled_at=clock_timestamp() WHERE company_id=$1 AND id=$2 AND grant_id=$3 AND tool=$4 AND outcome='authorized'")
                .bind(company).bind(id).bind(grant_id).bind(&body.tool).bind(&body.outcome).execute(&mut *tx).await.map_err(|e|db_err("outside agent action settle",e))?;
            if settled.rows_affected()!=1{return Err(error(StatusCode::CONFLICT,"action_not_pending"))}id
        }else{
            sqlx::query_scalar("INSERT INTO company_outside_agent_actions(company_id,grant_id,tool,outcome) VALUES($1,$2,$3,'authorized') RETURNING id")
                .bind(company).bind(grant_id).bind(&body.tool).fetch_one(&mut *tx).await.map_err(|e|db_err("outside agent action authorize",e))?
        };
        receipt(&mut tx,company,&actor,&format!("outside_agent_action_{}",body.outcome),id,json!({"grant_id":grant_id,"tool":body.tool})).await?;
        commit(tx).await?;Ok(Json(json!({"action_id":id})))
    }.await;
    finish(&st, company, result).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn s256_requires_correct_rfc7636_verifier() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(verify_pkce(verifier, challenge));
        assert!(!verify_pkce("short", challenge));
        assert!(!verify_pkce(verifier, verifier));
    }
    #[test]
    fn read_grants_never_authorize_mutations_or_approval_answers() {
        assert!(tool_allowed("read_chat", "read_only"));
        assert!(!tool_allowed("send_message", "read_only"));
        assert!(tool_allowed("send_message", "manage_chats"));
        assert!(!tool_allowed("respond_to_input", "manage_chats"));
        assert!(!tool_allowed("batch", "manage_chats"));
    }
}
