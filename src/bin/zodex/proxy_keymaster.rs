// MCP clients reach a Sprite through the Worker only with a keymaster OAuth
// access token. The Worker verifies the token, then adds the Sprite capability
// key from a Worker secret, so the key never appears in a client configuration.

const KEYMASTER_UNSET_MESSAGE: &str = "the registered Worker has no keymaster issuer; run `zodex sprite proxy deploy --keymaster-issuer <url>`";
const DEFAULT_KEYMASTER_OWNER: &str = "owner";
const PROXY_SECRETS_FILE: &str = "worker-secrets.json";

/// Explicit flags win, then the registered Worker's settings; the owner defaults to `owner`.
fn resolve_keymaster_settings(
    issuer: Option<&str>,
    owner: Option<&str>,
    registered: Option<&OperatorSpriteProxyRecord>,
) -> Result<KeymasterSettings> {
    let registered = registered.and_then(|proxy| proxy.keymaster.as_ref());
    let issuer = issuer
        .map(str::to_string)
        .or_else(|| registered.map(|keymaster| keymaster.issuer.clone()))
        .ok_or_else(|| {
            anyhow!(
                "MCP clients sign in to the Worker with keymaster; pass `--keymaster-issuer https://<your keymaster>`"
            )
        })?;
    let owner = owner
        .map(str::to_string)
        .or_else(|| registered.map(|keymaster| keymaster.owner.clone()))
        .unwrap_or_else(|| DEFAULT_KEYMASTER_OWNER.to_string());
    let settings = KeymasterSettings { issuer, owner };
    validate_keymaster_settings(&settings)?;
    Ok(settings)
}

fn validate_keymaster_settings(settings: &KeymasterSettings) -> Result<()> {
    let parsed = Url::parse(&settings.issuer)
        .with_context(|| format!("invalid keymaster issuer `{}`", settings.issuer))?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || parsed.origin().ascii_serialization() != settings.issuer
    {
        bail!(
            "keymaster issuer must be a lowercase HTTPS origin without a path, like https://api.keymaster.example.com"
        );
    }
    let owner = &settings.owner;
    if owner.is_empty()
        || owner.len() > 512
        || !owner
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"' && byte != b'\\')
    {
        bail!("keymaster owner must be printable ASCII without spaces or quotes");
    }
    Ok(())
}

/// Writes the Worker secret file passed to `wrangler deploy --secrets-file`.
/// It lives in the temporary Worker project and is removed with it.
fn write_proxy_worker_secrets(dir: &Path, sprite_key: &str) -> Result<()> {
    let path = dir.join(PROXY_SECRETS_FILE);
    let body = serde_json::to_vec(&serde_json::json!({ "SPRITE_MCP_KEY": sprite_key }))
        .context("failed to encode Worker secrets")?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .context("failed to create the temporary Worker secrets file")?;
    file.write_all(&body)
        .context("failed to write the temporary Worker secrets file")?;
    Ok(())
}

/// Reads the Sprite capability key the Worker adds upstream.
fn read_proxy_sprite_key(resolution: &ProxyOriginResolution) -> Result<String> {
    let sprite = resolution.sprite.as_ref().ok_or_else(|| {
        anyhow!(
            "the Worker holds the Sprite capability key; pass `--sprite <name>` so Zodex can read it from the Sprite"
        )
    })?;
    let remote_config = load_operator_sprite_record(sprite)?
        .map(|record| record.remote_config)
        .unwrap_or_else(|| DEFAULT_CONFIG_PATH.to_string());
    read_remote_sprite_mcp_key(&sprite.name, sprite.org.as_deref(), Path::new(&remote_config))
}

/// The public MCP URL clients add; it holds no secret.
fn sprite_mcp_url(worker_url: &str) -> Result<String> {
    let worker_url = normalize_worker_url(worker_url)?;
    let mut url = Url::parse(&worker_url).context("failed to parse registered Worker URL")?;
    url.set_path("/mcp");
    url.set_query(None);
    Ok(url.to_string())
}

/// Checks the live Worker names this keymaster for its own MCP URL and refuses
/// unauthenticated MCP requests.
fn verify_worker_keymaster(worker_url: &str, keymaster: &KeymasterSettings) -> Result<()> {
    let base = worker_url.trim_end_matches('/');
    let metadata_url = format!("{base}/.well-known/oauth-protected-resource/mcp");
    let raw = run_command_capture(
        "curl",
        &[
            "-fsS".to_string(),
            "--max-time".to_string(),
            "20".to_string(),
            metadata_url.clone(),
        ],
    )
    .with_context(|| format!("Worker protected resource metadata is unavailable at {metadata_url}"))?;
    check_worker_resource_metadata(&raw, base, keymaster)?;
    let mcp_status = probe_http_status(&format!("{base}/mcp"))?;
    if mcp_status != 401 {
        bail!("Worker answered an unauthenticated MCP request with HTTP {mcp_status}; expected 401");
    }
    Ok(())
}

fn check_worker_resource_metadata(
    raw: &str,
    worker_base: &str,
    keymaster: &KeymasterSettings,
) -> Result<()> {
    let value: serde_json::Value =
        serde_json::from_str(raw).context("Worker protected resource metadata is not JSON")?;
    let expected_resource = format!("{worker_base}/mcp");
    if value.get("resource").and_then(serde_json::Value::as_str) != Some(expected_resource.as_str()) {
        bail!("Worker protected resource metadata names a different resource than {expected_resource}");
    }
    if value.get("authorization_servers") != Some(&serde_json::json!([keymaster.issuer])) {
        bail!(
            "Worker trusts a different authorization server than {}; redeploy with `zodex sprite proxy deploy`",
            keymaster.issuer
        );
    }
    Ok(())
}
