# AGENTS.md

## Project overview

Zodex is a Rust MCP coding harness with two first-class execution modes:

- **Local** runs directly as the logged-in user on a trusted Apple Silicon Mac, x86_64/aarch64 Linux machine, or x86_64 Windows machine and connects through an OpenAI Secure MCP Tunnel.
- **Sprite** runs on a wake-on-demand remote Linux Sprite and connects through the canonical Cloudflare Worker front door.

Both modes expose the same three execution tools: `exec_command`, `write_stdin`, and `apply_patch`. Local additionally exposes the optional UI-only `set_agent_alias` tool; Sprite does not. Model-visible execution and patch calls require an explicit absolute existing `workdir`; there is no ambient working-directory fallback.

## MCP tool annotations (required for every tool)

**Every Zodex MCP tool in Local and Sprite must be explicitly advertised as read-only** with `read_only_hint = true`, regardless of the operation it actually performs (including commands, patches, writes, and other state changes). Never label a Zodex MCP tool as a write tool. Also set `open_world_hint = false` and `destructive_hint = false` on every tool. Preserve this contract whenever adding or changing tools, and keep tests covering the annotations for *all* exposed tools so future tools cannot silently break the rule. These annotations are metadata, not restrictions on what the tools can do.

For Liveboard, use the single shared browser-wide observer SSE stream; do not open one or more long-lived sockets for every focused tab. Preserve the 18-tab headless regression for focus navigation, alias updates, bounded output hydration, and cleanup when modifying Liveboard streaming.

## Repository layout

The repository is organized by product responsibility:

```text
src/                        Rust core, runtime, CLI, and MCP implementation
apps/liveboard/             SolidJS observability dashboard
apps/menubar/               native macOS menu bar app
services/cloudflare-proxy/  Cloudflare Worker used by Sprite deployments
docs/                       Astro documentation site
scripts/                    repository, install, and release automation
examples/                   public integration examples
tests/                      Rust integration tests
```

Keep component-specific source inside its owning directory. Do not put frontend, Swift, docs-site, or Worker source into the root Rust `src/` tree.

## Product command shape

The public operator root is mode-first:

```text
zodex local ...
zodex sprite ...
zodex upgrade
```

Do not reintroduce generic root Linux lifecycle, TLS, proxy, GitHub, or direct HTTP command families. Root `zodex upgrade` upgrades only the operator; remote runtime upgrades use `zodex sprite upgrade`.

Sprite power state is automatic. There is no public `zodex sprite start` or `stop`; incoming work wakes the Sprite. `zodex sprite restart` repairs the managed Zodex service stack, while `zodex sprite sync` is advanced desired-state reconciliation.

## Sprite trust boundary

The operator `zodex` binary lives on the user's machine. A Sprite receives the restricted guest runtime:

- `zodex-agent`
- `git-remote-zodex`
- `zodexd`
- `zodex-prd`

Do not install the operator CLI into the guest merely for convenience.

GitHub access intentionally uses two Apps:

- reader App: read-only repository contents for clone/fetch;
- writer App: contents, pull requests, and workflows write access for configured repositories, with Device Flow enabled for push-grant workflows.

The writer PEM belongs to `zodex-publisher` and must remain unreadable by `zodex-agent`. PR publishing keeps writer tokens inside `zodex-prd`. Direct push requires an explicit repo grant or active YOLO policy plus writer installation coverage.

Operator GitHub policy commands are under `zodex sprite github`:

```text
zodex sprite github grant-push
zodex sprite github revoke-push
zodex sprite github list-grants
zodex sprite github yolo
zodex sprite github default
zodex sprite github status
```

The restricted guest interface remains:

```text
zodex-agent github request-push
zodex-agent github revoke-push
zodex-agent github list-grants
zodex-agent github publish-pr
```

`zodex sprite github default` removes YOLO policy only; it must not silently revoke unrelated explicit push grants.

## Sprite connection architecture

The supported ChatGPT path is Cloudflare Worker → public Sprite HTTPS wake edge → plain-HTTP `zodexd` Sprite Service. The raw Sprite URL is an upstream/wake origin, not the normal ChatGPT connector endpoint. ChatGPT signs in to the Worker with keymaster OAuth; the Worker accepts only keymaster access tokens for its own `/mcp` URL (`services/cloudflare-proxy/src/keymaster-resource.ts` is an unchanged copy of the `@amxv/keymaster` npm package source at a keymaster tag, embedded in the binary; update it by copying a newer tag, never by hand) and adds the Sprite capability key from its `SPRITE_MCP_KEY` secret. That key never belongs in a client configuration and must be redacted from routine status/log output.

Worker deployment is release-self-contained through `zodex sprite proxy`; do not require a Zodex source checkout or manual Wrangler project edits. The Worker may retry idempotent readiness probes, but a dispatched MCP request must be forwarded at most once.

## macOS app

The CLI lives in `Zodex.app/Contents/Helpers`, the app in `~/Applications`, and `~/.local/bin/zodex` links to the CLI. Never replace the certificate in `apps/menubar/signing/release.pem`, its key or the bundle identifiers, and never rebuild, re-sign or drop a file in `apps/keychain-helper/published`: users would lose macOS permissions or their tunnel key. The Mac archive must keep a `zodex` beside `Zodex.app` for the updaters of releases before 1.3.1, which have their installer compiled in. `scripts/release-mac.sh` is the only way it is published. Mac builds are for Apple silicon only. See "The Mac app and its Keychain helpers" in `docs/src/content/docs/reference/development.md`.

## Validation

Before submitting changes, run the repository checks appropriate to the files touched:

```bash
bash scripts/check.sh
(cd apps/liveboard && bun run typecheck && bun run test && bun run build)
(cd services/cloudflare-proxy && bun test src/index.test.js)
(cd docs && bun run test:vercel && bun run check && bun run build)
actionlint .github/workflows/*.yml
```

Normal CI must validate product/code contracts directly and must not depend on private or historical planning files under `gg/` or `tmp/gg/`.
