# Website deployment

The website and project dashboard have different trust boundaries. `lyot-site` is a Linux executable built from the source tree for the website operator. It embeds a fixed set of pages and assets. It has no workspace, account store, mail handler, command API or dashboard. It is excluded from both developer and self-hosted server bundles.

For a local tour with the synthetic mailbox, use [the development launchers](deploy.md). Keep the dashboard, team API and local site preview on private listeners. Only the website origin belongs behind the public HTTPS tunnel.

## Check the exact public build locally

From the source checkout, run the following commands. They require no domain credentials.

```sh
cargo build --locked --release -p lyot-site
python3 -IB tests/origin.py target/release/lyot-site
./target/release/lyot-site --listen 127.0.0.1:8632 --public-url https://lyot.dev
```

Open the printed loopback URL. Stop the process with Ctrl+C. The local URL disables indexing. While it runs, check a request with the intended host from another shell.

```sh
curl --fail -H 'Host: lyot.dev' http://127.0.0.1:8632/healthz
sha256sum target/release/lyot-site
```

The JSON field `binary_sha256` should match the executable. For browser testing, install the locked dependencies under `web` and Playwright Chromium. Run `(cd web && node tests/origin.mjs)`. Use `LYOT_BROWSER=firefox` with Playwright Firefox for a second engine. The test intercepts requests to the canonical URLs and serves each one from a fresh loopback process. It checks the pages, links and interactive report without contacting the live domain.

## Roll out the website

1. Generate the site with `python3 -IB scripts/site.py` after building the CLI. Confirm the examples match its output. The website build strips the marked local test blocks and refuses unexpected preview markup or stale script and stylesheet hashes.
2. Build a reviewed, signed revision for the host architecture with Cargo package and binary `lyot-site`. The domain in `release.toml` is a target. The manifest creates no GitHub repository, DNS records or downloads.
3. Place `staging-web.lyot.dev` behind access control before connecting it to a dedicated loopback listener. Pass `--public-url https://staging-web.lyot.dev`. Check the HTTPS certificate, anonymous access denial and authenticated health digest. Staging sends `noindex` and disallows crawlers.
4. Use the same verified binary on a separate listener with `--public-url https://lyot.dev`. Preserve the request Host. Redirect `www.lyot.dev` to the apex. Avoid rewriting missing paths to the homepage.
5. Before opening access, compare existing DNS records, check DNSSEC delegation, verify TLS on both names and review the public installation instructions. Check the sitemap, `/llms.txt`, preview image, 404 status and the absence of form and API handlers. Remove the gate only for approved hosts.

For rollback, restore the last signed site revision on its original listener and verify the previous digest. If no previous revision exists, close access at the edge. The product services need no changes.
