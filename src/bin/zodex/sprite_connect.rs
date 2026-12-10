fn read_remote_sprite_mcp_key(
    sprite: &str,
    org: Option<&str>,
    remote_config: &Path,
) -> Result<String> {
    let exec_args = vec![
        "sudo".to_string(),
        "cat".to_string(),
        remote_config.display().to_string(),
    ];
    let raw = run_sprite_exec_sensitive(sprite, org, &exec_args)?;
    parse_remote_sprite_mcp_key(&raw)
}

fn parse_remote_sprite_mcp_key(raw: &str) -> Result<String> {
    let parsed: toml::Value = toml::from_str(raw).context("failed to parse remote Sprite config")?;
    let key = parsed
        .get("api_key")
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("remote Sprite config is missing api_key"))?;
    Ok(key.to_string())
}

fn validate_sprite_connect_worker(
    status: &ProxyWorkerStatus,
    expected_build: &str,
    expected_origin: &str,
) -> Result<()> {
    if proxy_worker_build_state(status, expected_build) != "current" {
        bail!("registered Worker is stale or foreign; run `zodex sprite proxy deploy`");
    }
    if status.sprite_origin.as_deref() != Some(expected_origin) {
        bail!(
            "registered Worker points at a different Sprite origin; run `zodex sprite proxy deploy`"
        );
    }
    Ok(())
}

fn connect_sprite(sprite: Option<&str>, org: Option<&str>) -> Result<()> {
    let resolved = resolve_remote_sprite(sprite, org)?;
    let record = load_operator_sprite_record(&resolved)?.ok_or_else(|| {
        anyhow!(
            "Sprite `{}` is not registered locally; run `zodex sprite setup` first",
            resolved.name
        )
    })?;
    let proxy = record.proxy.ok_or_else(|| {
        anyhow!(
            "Sprite `{}` has no permanent Worker registered; run `zodex sprite proxy deploy` first",
            resolved.name
        )
    })?;
    let expected_build = proxy_worker_build_id();
    if proxy.worker_build != expected_build {
        bail!(
            "registered Worker build is stale; run `zodex sprite proxy deploy` before connecting"
        );
    }
    let status = proxy_worker_status(&proxy.worker_url).with_context(|| {
        "registered Worker is unreachable; run `zodex sprite proxy deploy` to repair it"
    })?;
    let sprite_info = sprite_url_info(&resolved.name, resolved.org.as_deref())?;
    let sprite_origin = sprite_info
        .url
        .ok_or_else(|| anyhow!("Sprite URL is unavailable; rerun `zodex sprite proxy deploy`"))?;
    let sprite_origin = normalize_proxy_origin(&sprite_origin)?;
    validate_sprite_connect_worker(&status, &expected_build, &sprite_origin)?;

    let keymaster = proxy
        .keymaster
        .as_ref()
        .ok_or_else(|| anyhow!(KEYMASTER_UNSET_MESSAGE))?;
    verify_worker_keymaster(&proxy.worker_url, keymaster)?;
    let mcp_url = sprite_mcp_url(&proxy.worker_url)?;
    let copied = best_effort_copy_to_clipboard(&mcp_url);

    println!("sprite: {}", resolved.name);
    if let Some(org) = resolved.org.as_deref() {
        println!("org: {org}");
    }
    println!("worker-url: {}", proxy.worker_url);
    println!("mcp-url: {mcp_url}");
    if copied {
        println!("mcp-url-copied: yes");
    }
    println!("sign-in: keymaster at {}", keymaster.issuer);
    println!("ChatGPT setup:");
    println!("  1. List {mcp_url} as a resource in keymaster if it is not already there.");
    println!("  2. Enable Developer Mode for custom apps in Settings → Apps (or Workspace Settings → Apps).");
    println!("  3. Create a custom app with the MCP URL above and Authentication: OAuth. Leave the client ID and secret empty.");
    println!("  4. Sign in to keymaster with your passkey when ChatGPT opens it, and approve ChatGPT for this Sprite.");
    println!("  5. Scan Tools, confirm the Zodex tools, then Create the app.");
    println!("note: full write/modify MCP requires a ChatGPT workspace/plan that currently supports full MCP.");
    Ok(())
}
