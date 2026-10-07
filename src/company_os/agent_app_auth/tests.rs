use super::*;

fn doc(client_id: &str) -> Value {
    json!({
        "client_id": client_id,
        "client_name": "Example Agent",
        "client_uri": "https://agent.example",
        "redirect_uris": ["https://agent.example/callback", "http://127.0.0.1:33418/callback"],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    })
}

#[test]
fn client_id_must_be_an_https_url_with_a_path_and_no_userinfo_fragment_or_dot_segments() {
    assert!(validate_client_id("https://agent.example/oauth/client.json").is_ok());
    assert!(validate_client_id("https://agent.example/").is_ok());
    for refused in [
        "http://agent.example/client.json",
        "https://agent.example",
        "https://user@agent.example/client.json",
        "https://agent.example/client.json#frag",
        "https://agent.example/a/../client.json",
        "https://agent.example/./client.json",
        "https://agent example/client.json",
        "",
    ] {
        assert!(validate_client_id(refused).is_err(), "{refused} must be refused");
    }
    assert!(validate_client_id(&format!("https://a.example/{}", "x".repeat(600))).is_err());
}

#[test]
fn redirect_and_resource_urls_are_https_or_loopback_http_only() {
    for allowed in [
        "https://agent.example/callback",
        "http://127.0.0.1:33418/callback",
        "http://localhost:8080/cb",
        "http://[::1]:9/cb",
    ] {
        assert!(validate_https_or_loopback(allowed).is_ok(), "{allowed}");
    }
    for refused in [
        "http://agent.example/callback",
        "https://agent.example/cb#x",
        "https://u:p@agent.example/cb",
        "javascript:alert(1)",
        "ftp://agent.example/cb",
    ] {
        assert!(validate_https_or_loopback(refused).is_err(), "{refused}");
    }
    assert!(is_loopback_redirect("http://127.0.0.1:33418/callback"));
    assert!(!is_loopback_redirect("https://agent.example/callback"));
    assert_eq!(
        redirect_host("http://127.0.0.1:33418/callback").as_deref(),
        Some("127.0.0.1:33418")
    );
}

#[test]
fn metadata_document_must_name_its_own_url_and_list_valid_redirects() {
    let id = "https://agent.example/client.json";
    let parsed = parse_client_metadata(id, &doc(id)).expect("valid document");
    assert_eq!(parsed.client_name, "Example Agent");
    assert!(parsed.allows_redirect("https://agent.example/callback"));
    assert!(
        !parsed.allows_redirect("https://agent.example/callback/"),
        "redirects are exact-match"
    );

    let mut mismatched = doc(id);
    mismatched["client_id"] = json!("https://other.example/client.json");
    assert!(parse_client_metadata(id, &mismatched).is_err(), "client_id must equal the URL");

    let mut confidential = doc(id);
    confidential["token_endpoint_auth_method"] = json!("client_secret_basic");
    assert!(parse_client_metadata(id, &confidential).is_err(), "public clients only");

    let mut bad_redirect = doc(id);
    bad_redirect["redirect_uris"] = json!(["http://agent.example/callback"]);
    assert!(parse_client_metadata(id, &bad_redirect).is_err(), "plain http redirect refused");

    let mut no_code_grant = doc(id);
    no_code_grant["grant_types"] = json!(["client_credentials"]);
    assert!(parse_client_metadata(id, &no_code_grant).is_err());

    let mut control_name = doc(id);
    control_name["client_name"] = json!("Agent\u{7}");
    assert!(parse_client_metadata(id, &control_name).is_err());
}

#[test]
fn metadata_cache_follows_max_age_and_never_caches_no_store() {
    assert_eq!(cache_lifetime(None), Some(CIMD_DEFAULT_CACHE));
    assert_eq!(cache_lifetime(Some("public, max-age=60")), Some(Duration::from_secs(60)));
    assert_eq!(cache_lifetime(Some("max-age=999999")), Some(CIMD_MAX_CACHE));
    assert_eq!(cache_lifetime(Some("max-age=0")), None);
    assert_eq!(cache_lifetime(Some("no-store")), None);
    assert_eq!(cache_lifetime(Some("max-age=60, no-cache")), None);
}

#[test]
fn scopes_are_normalized_to_a_non_empty_subset_of_the_agent_app_set() {
    assert_eq!(
        normalize_scopes(&[" company_os:tasks".into(), "company_os:customers".into(), "company_os:tasks".into()])
            .unwrap(),
        vec!["company_os:customers".to_string(), "company_os:tasks".to_string()]
    );
    assert!(normalize_scopes(&[]).is_err());
    assert!(normalize_scopes(&["  ".into()]).is_err());
    assert!(normalize_scopes(&["company_os:policy".into()]).is_err());
}

#[test]
fn refresh_tokens_carry_their_company_and_reject_tampering() {
    let company = Uuid::new_v4();
    let raw = format!("hsmp_{}", "a".repeat(64));
    let encoded = encode_refresh_token(company, &raw);
    assert_eq!(decode_refresh_token(&encoded), Some((company, raw.as_str())));
    assert_eq!(decode_refresh_token(&raw), None, "a bare principal token is not a refresh token");
    assert_eq!(decode_refresh_token("hsmar_nothex_hsmp_x"), None);
    assert_eq!(decode_refresh_token(&format!("hsmar_{}_short", company.simple())), None);
}

#[test]
fn agent_app_access_tokens_carry_their_own_prefix() {
    let token = mint_agent_app_access_token();
    assert!(token.starts_with(ACCESS_PREFIX), "{token}");
    assert!(!token.starts_with("hsmp_"), "never shaped like a CLI token");
    assert_eq!(token.len(), ACCESS_PREFIX.len() + 64);
    assert!(token[ACCESS_PREFIX.len()..]
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit()));
}

#[test]
fn pkce_inputs_are_checked_for_shape() {
    let verifier = "v".repeat(43);
    assert!(valid_code_verifier(&verifier));
    assert!(!valid_code_verifier("short"));
    assert!(!valid_code_verifier(&format!("{}!", "v".repeat(43))));
    assert!(valid_code_challenge(&s256(&verifier)));
    assert!(!valid_code_challenge("plain-challenge"));
}
