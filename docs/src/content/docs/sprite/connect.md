---
title: "Connect ChatGPT"
description: "Use the canonical Cloudflare Worker front door, sign in with keymaster OAuth, and add a Sprite deployment to ChatGPT."
order: 2
category: Sprite
summary: "Verify the raw wake origin and permanent Worker, list the Worker in keymaster, then add the MCP URL from zodex sprite connect to ChatGPT with OAuth."
---

This page is **Sprite-specific**. Zodex Local connects through the [OpenAI Secure MCP Tunnel](/docs/local/setup) and does not use this Cloudflare/Sprite front door.

## The supported path

```text
ChatGPT (signed in through keymaster)
  → https://<worker>.workers.dev/mcp       Authorization: Bearer <keymaster access token>
  → Cloudflare Worker                      verifies the token, adds the Sprite key
  → public https://<sprite>.sprites.app wake edge
  → zodexd HTTP service
```

The Worker is canonical because it can perform idempotent readiness/wake checks before forwarding a request. Once an MCP request is dispatched upstream, Zodex forwards it **at most once**; it does not replay a possibly side-effecting tool call after an ambiguous failure.

## Sign-in with keymaster

MCP clients sign in with OAuth 2.1 through a [keymaster](https://keymaster.ashray.xyz) authorization server. The Worker is a protected resource:

- it serves RFC 9728 metadata at `/.well-known/oauth-protected-resource/mcp`, naming your keymaster;
- it answers `/mcp` without a valid token with 401 and a `WWW-Authenticate` challenge, which starts sign-in in ChatGPT;
- it accepts only one-hour keymaster access tokens issued for its own `https://<worker>/mcp` URL and your owner subject, verified offline against keymaster's published keys;
- it then calls the Sprite with the Sprite capability key, which it holds as the `SPRITE_MCP_KEY` Worker secret. The client's token and query string never reach the Sprite.

The MCP URL holds no secret. Revoke ChatGPT on keymaster's connections page; its current access token stops working within an hour.

## Raw origin versus Worker URL

The Sprite's raw HTTPS URL must be public so Cloudflare can wake and reach it. Inspect it with current Sprite CLI syntax:

```bash
sprite info dev
```

If URL auth needs repair:

```bash
sprite config update --url-auth public dev
```

A public raw origin is **not** equivalent to public Zodex execution. Its `/mcp` still requires the Zodex capability key, which only the Sprite config and the Worker secret hold, and the deleted privileged `/v1` command API is not part of the public surface.

## Verify each layer

```bash
zodex sprite proxy status --sprite dev
zodex sprite proxy verify --sprite dev
zodex sprite health --sprite dev
```

`proxy verify` checks the raw origin, the registered Worker, and that the Worker names your keymaster and refuses unauthenticated MCP requests. `health` checks the supported end-to-end Sprite chain, running the MCP handshake against the Sprite with its key.

If no permanent Worker is registered, deploy it from the installed operator:

```bash
zodex sprite proxy deploy --sprite dev --keymaster-issuer https://api.keymaster.example.com
```

`--keymaster-owner` sets the owner subject; it defaults to `owner`. Both are saved with the Worker registration, so later deploys and upgrades reuse them. The deploy reads the Sprite capability key from the Sprite and uploads it as a Worker secret. No source checkout or hand-edited Wrangler project is required.

### First unauthenticated Cloudflare deploy

With a current Wrangler-capable runner, Zodex can fall back to Wrangler's temporary deployment flow. It prints a live Worker URL and one-time claim URL.

- Treat the **claim URL as a secret**.
- Claim it within **60 minutes**.
- Zodex does not persist it.
- Wrangler may cache temporary deployment credentials/claim state in its own global config directory.
- Claiming the Worker does not give future CLI sessions permanent Cloudflare authentication.

After claim:

```bash
wrangler login --use-keyring
zodex sprite proxy deploy --sprite dev
```

If several Cloudflare accounts are available, Zodex refuses to guess. Pass the intended account:

```bash
zodex sprite proxy deploy --sprite dev --cloudflare-account <id-or-name>
```

## Get the MCP URL

```bash
zodex sprite connect --sprite dev
```

`connect` requires a current registered Worker, validates that it points to the selected Sprite origin and names your keymaster, prints the MCP URL (`https://<worker>.workers.dev/mcp`) and copies it to the clipboard.

Add that URL to keymaster's resources (`KEYMASTER_RESOURCES_JSON`) before connecting; keymaster refuses to issue tokens for servers it does not list.

## Add the custom app in ChatGPT

1. Enable Developer Mode in **Settings → Apps** (or Workspace Settings → Apps).
2. Create a custom app with the MCP URL and **Authentication: OAuth**. Leave the client ID and secret empty.
3. ChatGPT opens keymaster. Sign in with your passkey, check the page names ChatGPT and this Sprite, and approve.
4. Scan the tools, confirm `exec_command`, `write_stdin`, and `apply_patch`, then create the app.

Most OpenAI paid plans support custom MCP servers.

## Reconnect later

You do not need to reconstruct the endpoint from runtime config. Run:

```bash
zodex sprite connect --sprite dev
```

If it says the Worker is stale, foreign, or has no keymaster issuer, repair the front door first:

```bash
zodex sprite proxy status --sprite dev
zodex sprite proxy deploy --sprite dev --keymaster-issuer https://api.keymaster.example.com
zodex sprite proxy verify --sprite dev
```
