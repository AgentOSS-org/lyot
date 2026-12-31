# Security and privacy

## Report a vulnerability

Please report security problems privately, never in a public issue.

1. Use [private vulnerability reporting](https://github.com/AgentOSS-org/lyot/security/advisories/new) on this repository.
2. Or email `contact@agentoss.org`.

Include the output of `lyot --version`, your operating system and a minimal example made from synthetic data.

## What to know before you use Lyot

Lyot is a single-binary local CLI with no background daemon and no telemetry. The only command that uses the network is `lyot update`, and only when you run it.

Use a separate OS account on your computer for sensitive work. Workspaces separate profiles and history within one OS account and rely on operating system permissions. Local storage is plaintext SQLite. See [storage](docs/storage.md) for file permissions, cleanup, backups and retention. Raw caching is opt-in (except when the Claude Code hook intercepts an oversized tool result and caches it locally for one hour so the agent can pull exact fields without re-running the command). Do not use real confidential data to test a development build.

- The optional [agent hook](docs/agent.md) can show the complete original via `lyot raw ID`. Only route tools already authorized for full display. Never use Lyot for redaction. A host can retain tool output independently. Use a trusted binary and environment.
- Optional schema guards persist field names and types locally. Field names can contain private data. Use a trusted representative sample and review [guard retention](docs/schema.md) before enrollment. Treat candidate mappings as untrusted until independently verified. A shape fingerprint cannot authenticate an input or validate business meaning.
- Input is untrusted. XML external entities and entity expansion are disabled, and YAML alias expansion is bounded. Still, a table or narrower view can contain private data, misleading instructions, or identifiers. Keep the original when it matters. Unknown inbox metadata disables automatic chat. Explicit projections deliberately drop other fields. Field names, source labels and profile rules themselves can be sensitive.
- `lyot run` executes a local program with your permissions and environment. It never deliberately passes arguments through an extra shell. Never execute command text provided by an untrusted tool. Consider upstream effects and avoid secrets in arguments. Child stderr is discarded unless you add `--show-stderr`, which prints its last lines with control characters escaped. They can hold secrets. A timeout cannot undo a command.
- A failure can occur after an upstream change or after a database commit. Check actual state before retrying. Clear, expiry and eviction are irreversible through the application. Deletion cannot guarantee erasure from backups, WAL remnants or storage media.

Share only a minimal synthetic reproduction, OS and version. Never paste private URLs, tokens, or database files into a public issue.

Local usage and format counters persist after history deletion (`lyot clear --yes`) so `lyot stats` and `lyot usage` keep cumulative token savings. `lyot stats` and `lyot stats --save` output only aggregate counts and format names, never source names, file paths, or payload values. Run `lyot reset-usage --yes` to discard local counters. Review [storage](docs/storage.md) for details.
