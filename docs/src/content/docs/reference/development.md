---
title: "Development"
description: "Maintainer reference for building, testing, and releasing Zodex itself; not required to operate Sprite or Local."
order: 3
category: Reference
summary: "Repository-maintainer checks for runtime, CLI, scripts, releases, and docs."
---

## Rust checks

Run the full Rust test suite:

```bash
cargo test --quiet
```

For CLI behavior changes, also inspect help output:

```bash
cargo run --quiet --bin zodex -- --help
cargo run --quiet --bin zodex -- sprite --help
cargo run --quiet --bin zodex -- proxy --help
cargo run --quiet --bin zodex -- github --help
cargo run --quiet --bin zodex-agent -- --help
cargo run --quiet --bin zodex-agent -- github publish-pr --help
```

The tests cover binary manifests, CLI behavior, GitHub App scripts, install behavior, Sprite scripts, zodex-agent forwarding, MCP tool registration, session handling, redaction, patch application, and mode-first product contracts.

## The Mac app and its Keychain helpers

On macOS the CLI lives in `Zodex.app/Contents/Helpers/zodex`, the app in `~/Applications`, and the `zodex` command links to the CLI, so an update always replaces both. `apps/menubar/build.sh OUTPUT.app CLI_BINARY` builds the app. Mac releases are signed with the certificate in `apps/menubar/signing/release.pem`, which `scripts/install.sh` pins. Its key is the `MACOS_SIGNING_KEY_BASE64` Actions secret and the Keychain item `amxv/zodex release signing key`. Never replace either, or the bundle identifiers: users would lose their macOS permissions, and installed copies would refuse the update. Builds without the key are ad-hoc signed, for development only, and the installer refuses them.

The tunnel key is a login Keychain item that macOS gives only to the exact helper binary that stored it. Three were ever published, and all of them are in `apps/keychain-helper/published` and in every app, byte for byte. An install uses the one named in `~/.config/zodex/keychain-helper`, or `zodex-keychain-v1-cb79dd24` without that file. A helper serves only a `zodex` in its own folder that is signed as `com.amxv.zodex.local`. Never rebuild, re-sign or drop a published helper, and never change the default: users would lose their tunnel key or get password prompts. `apps/keychain-helper/src` is their source.

`scripts/install.sh` also moves installs from before 1.3.1, which kept the CLI, the app and the helper side by side. The updater of those releases has its own installer compiled in and still installs a new release that way, so the new CLI finishes the move the next time Local starts or the menu bar looks for updates (`src/bin/zodex/mac_move.rs`). For those updaters the release archive must keep a `zodex` beside `Zodex.app`.

## Liveboard checks

Liveboard is an isolated frontend app under `apps/liveboard`. Its production assets are embedded into the Linux, macOS, and Windows `zodex` operator binaries by `build.rs`.

For visual development against the real currently running Local runtime, use the attached dev server:

```bash
cd apps/liveboard
bun run dev:live
```

The launcher builds a repo-local Zodex viewer once, resolves the active runtime with `zodex local watch url`, and runs Vite with HMR. Vite proxies Liveboard API, SSE, and preference requests through that runtime-owned same-origin capability host, so the observability bearer remains outside browser JavaScript. It does not restart or replace the running Local runtime.

```bash
cd apps/liveboard
bun install --frozen-lockfile
bunx playwright install chromium webkit
bun run typecheck
bun run test
bun run test:browser
bun run test:browser:webkit
bun run build
```

Do not commit `apps/liveboard/node_modules/` or `apps/liveboard/dist/`.

For an embed-required operator validation, build the frontend first and then run Cargo with:

```bash
ZODEX_LIVEBOARD_EMBED_REQUIRED=1 cargo test
```

CI builds the frontend for native Linux, macOS, and Windows operator validation. Release jobs also embed the same Liveboard assets into every supported Local operator artifact.

## Docs site checks

Run:

```bash
cd docs
bun install
bun run test:vercel
bun run check
bun run build
```

Do not commit generated Astro output:

```text
.astro/
dist/
node_modules/
```

These paths are ignored.

## Docs content rules

Keep docs tied to actual zodex behavior:

- mention the real binaries: `zodex`, `zodex-agent`, `git-remote-zodex`, `zodexd`, `zodex-prd`
- distinguish operator-machine commands from Sprite-side commands
- keep the read/write access model explicit
- explain when a command needs an active grant
- keep MCP as the supported remote coding transport; do not reintroduce deleted legacy transports
- update command examples when Clap arguments change
- when Local observability routes, response fields, filters, SSE event types, discovery fields, API/presentation versions, or recovery semantics change, update [Local observability API](/docs/local/observability-api) in the same change
- when Liveboard/TUI controls, board behavior, presentation, or recovery UX changes, update [Watch and Liveboard](/docs/local/watch) in the same change

## Repository scripts

Useful scripts include:

```bash
scripts/install.sh
scripts/release-mac.sh
scripts/mint-gh-app-installation-token.sh
scripts/protect-main-branch.sh
scripts/github_actions_fail_fast.py
```

Run script-specific tests when changing them:

```bash
cargo test --quiet --test install_script
cargo test --quiet --test github_app_scripts
```

## Release awareness

The crate version is defined in `Cargo.toml`. The repository uses tagged releases. Pushing a `v*` tag runs `release.yml`, which publishes the Linux and Windows archives, and `release-macos.yml`, which waits for that release. Its Linux job cross-compiles the CLI for Apple silicon, so Rust never needs a Mac. Its Mac job passes that CLI to `scripts/release-mac.sh`, which builds the Swift app (Swift 6 mode, Swift 6.4.4, Xcode 27.3) and signs, tries and publishes the Mac archive. If no Mac runner has started about 10 minutes after the release appeared, publish from the maintainer's Mac, with the CLI from the same run:

```bash
run="$(gh run list --workflow release-macos.yml --branch vX.Y.Z --limit 1 --json databaseId --jq '.[0].databaseId')"
gh run download "$run" --name macos-cli --dir /tmp/zodex-cli
scripts/release-mac.sh X.Y.Z --cli /tmp/zodex-cli/zodex
```

When a release changes CLI arguments, binary names, setup behavior, service layout, Liveboard assets, or public observer contracts, update the docs site in the same change.
