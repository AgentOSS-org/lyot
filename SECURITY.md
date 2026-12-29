# Security and privacy

## Report a vulnerability

Please report security problems privately, never in a public issue.

1. Use [private vulnerability reporting](https://github.com/AgentOSS-org/lyot/security/advisories/new) on this repository.
2. Or email `contact@agentoss.org`.

Include the output of `lyot --version`, your operating system and a minimal example made from synthetic data. Fixes ship in the latest 0.1.x release.

## What to know before you use Lyot

Use a separate account on your computer for sensitive work. Personal workspaces rely on operating system permissions. The optional team service has its own project accounts. Workspaces separate profiles and history within one OS account. Local storage is plaintext. See [storage](docs/storage.md) for file permissions, cleanup, backups and retention. Raw caching is opt-in. Do not use real confidential data to test a development build.

- The optional [agent hook](docs/agent.md) can show the complete original. Only route tools already authorized for full display. Never use Lyot for redaction. A host can retain tool output independently. Use a trusted plugin directory, binary and environment. Cache consent for host displays is separate from ordinary CLI retention.
- Optional schema guards persist field names and types locally. Field names can contain private data. Use a trusted representative sample and review [guard retention](docs/schema.md) before enrollment. Treat candidate mappings as untrusted until independently verified. A shape fingerprint cannot authenticate an input or validate business meaning.
- Input is untrusted. A table or narrower view can still contain private data, misleading instructions or identifiers. Keep the original when it matters. Unknown inbox metadata disables automatic chat. Explicit projections deliberately drop other fields. Field names, source labels and profile rules themselves can be sensitive.
- Run executes a local program with your permissions and environment. It never deliberately passes arguments through an extra shell. Never execute command text provided by an untrusted tool. Consider upstream effects and avoid secrets in arguments. Child stderr is discarded unless you add `--show-stderr`, which prints its last lines with control characters escaped. They can hold secrets. A timeout cannot undo a command.
- The optional local dashboard binds 127.0.0.1. Its printed URL is a one-time credential valid for five minutes. The link carries its key in the fragment. The browser removes the fragment and submits the key to the same-origin session endpoint. Only the first valid exchange sets a SameSite=Strict HttpOnly cookie on the API path. A GET or link preview without JavaScript cannot redeem the key. Sessions expire one hour after server startup or at shutdown. Use a trusted browser. Do not forward, publish, share, record or screenshot this URL. Loopback HTTP is intended solely for a trusted machine. Cookies are host-scoped across ports. Other local software, extensions, browser history, clipboard managers or a compromised same-user process may observe local data. Keep the personal dashboard local.
- The [team daemon](docs/team.md) is a separate service for one project. It requires a bearer token for its data API. Issue one per principal on the host. Token digests are stored separately from personal histories. Treat the host operator and its OS account as trusted. Keep the loopback port private. Use a verified tunnel for remote access and stop watch clients when a tunnel is unavailable. Revoke lost credentials immediately.
- Members can see proposals and decision history, including field names, reasons, selectors and optional measured counts. Review these values before sharing. Use synthetic fixtures to check that a new view preserves failures, warnings and continuation markers. An approved rule can still hide information or include private fields. Team access does not imply data redaction or model safety.
- The dashboard checks Host, Origin, content type, a request header and the session before API operations. It never exposes command execution, filesystem arguments or arbitrary workspace switching. The separate site preview has no dashboard API. Its notice demonstration only accepts demo@example.test and performs no mail delivery.
- A failure can occur after an upstream change or after a database commit. Check actual state before retrying. Clear, expiry and eviction are irreversible through the application. Deletion cannot guarantee erasure from backups, WAL remnants or storage media.

Share only a minimal synthetic reproduction, OS and version. Never paste private URLs, tokens, user records or database files into a public issue.

Usage counters persist after history deletion. Reporting is optional and covers the entire current enrollment, even when a watch follows one source. Members can see reported source names, accounts, lifetime counts and up to 90 days of daily UTC totals. These dates can reveal work patterns. Stop existing reporting watchers before upgrading and confirm consent before resuming. The server binds each report to the authenticated account. Members can supply inaccurate totals for their own account. Do not use the figures for billing or as an audit trail. Review [reporting scope](docs/connection.md) and [reset behavior](docs/storage.md) before enabling uploads.
