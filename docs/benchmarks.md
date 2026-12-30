# Benchmarks

**In every test, the Lyot CLI cut what the model reads by more than 90% against raw JSON. Against `jq`, Lyot cut API cost 28% and shell output 59% in the 10-call live test (unguided `jq`), and printed 31% less overall (56% less in Round 2) on GPT-6.3-Astra against guided `jq`, while 20-call API cost was close across both models.** What Lyot adds there is the error when a field goes missing, and filters you can save and share.

### Live: twenty calls in two rounds, two models

Agents ran the same ten checks at 09:00 and again at 13:00, on made-up API responses that rename two fields after call 12. Each setup ran three times per model at medium effort in an offline container. Figures are the median, with the lowest and highest in brackets.

| Model and setup | Correct | Shell output, `o200k_base` tokens | Context at the end | API cost |
| --- | ---: | ---: | ---: | ---: |
| **Claude Opus 5.6** | | | | |
| Raw JSON | 60/60 | 157,404 (156,721–157,436) | 276,715 | $1.624 ($1.564–$1.654) |
| `jq` | 60/60 | 10,312 (9,360–10,625) | 49,024 | $0.303 ($0.300–$0.321) |
| `jq` with a short guide | 60/60 | **7,871** (7,400–8,119) | **45,510** | **$0.278** ($0.276–$0.288) |
| Lyot CLI | 60/60 | 8,636 (4,897–8,684) | 47,233 | $0.292 ($0.255–$0.300) |
| **GPT-6.3-Astra** | | | | |
| Raw JSON | 60/60 | 156,001 | 173,459 | $2.285 ($2.284–$2.297) |
| `jq` | 60/60 | 3,195 (2,312–3,726) | 19,224 | $0.208 ($0.185–$0.221) |
| `jq` with a short guide | 60/60 | 3,801 (3,470–4,344) | 19,521 | **$0.197** ($0.192–$0.204) |
| Lyot CLI | 60/60 | **2,627** (1,920–2,663) | **19,082** | $0.212 ($0.153–$0.355) |

Against raw JSON, the median Lyot run cost 5.6x less on Opus and 10.8x less on GPT. The fair comparison for Lyot is `jq` with a guide, because the Lyot agents had one too. There the median cost was slightly lower for `jq` on both models, and the ranges overlap.

On GPT-6.3-Astra, the second round alone took a median of 705 tokens of shell output with the Lyot CLI, against 1,208 with `jq` (42% less), 1,598 with guided `jq` (56% less) and 78,101 with raw JSON. On Opus, the second round was close: 2,951, 3,080 and 3,136 tokens for the first three.

### Live: ten calls, one incident

Claude Opus 5.6 at medium effort triaged ten made-up JSON responses of 37 to 48 KB, including one feed that renames `status` to `state`. Three runs per setup. Here the `jq` agents had no guide.

| | Raw JSON | `jq` | Lyot CLI | Lyot hook |
| --- | ---: | ---: | ---: | ---: |
| Correct answers | 30/30 | 30/30 | 30/30 | 30/30 |
| Shell output, `o200k_base` tokens | 137,383 (137,382–138,514) | 12,093 (11,420–14,653) | **5,000** (3,956–6,261) | 21,192 (5,345–31,442) |
| Peak context, tokens | 254,435 (253,904–255,406) | 51,284 (49,245–53,802) | **39,804** (38,143–41,413) | 41,849 (40,751–49,509) |
| API cost, 5-minute cache | $1.447 ($1.435–$1.455) | $0.297 ($0.278–$0.302) | **$0.213** ($0.211–$0.236) | $0.283 ($0.267–$0.344) |
| API cost, 1-hour cache | $2.174 ($2.160–$2.185) | $0.414 ($0.389–$0.427) | **$0.295** ($0.289–$0.324) | $0.372 ($0.352–$0.456) |
| Wall time | 32 s (31–35) | 17 s (17–23) | 17 s (13–17) | 32 s (31–39) |

### Calculated: four kinds of data, one saved filter

Tokens the model reads, with fixed commands and no model. Lyot starts knowing nothing: its totals include the 416-token agent skill and one `lyot try`. `jq` starts by printing one full record.

| Workload | Lyot saves, call 1 | Lyot saves, 10 calls | Unfiltered, 10 calls | Lyot, 10 calls | `jq`, 10 calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| GitHub Actions runs | 93.5% | 98.9% | 188,460 | **2,166** | 3,871 |
| Kubernetes pods | 93.2% | 98.7% | 152,236 | 1,966 | **1,770** |
| CI triage, field renamed on call 7 | 92.5% | 97.9% | 137,371 | 2,926 | **2,363** |
| Billing events | 92.2% | 98.2% | 124,878 | 2,243 | **1,459** |

A correct `jq` filter prints less on three of the four, because Lyot also prints column names and how many records matched. Lyot wins on GitHub runs, where one full record is large and `lyot try` is not.

<details>
<summary>Methodology and caveats</summary>

**All three**

- The data is synthetic. Your data will give other numbers.
- Costs use API list prices from December 2026, per million tokens. Opus 5.6: $4 input, $20 output, $0.20 cache read, and $5 (5-minute) or $8 (1-hour) cache write. GPT-6.3-Astra: $8 input, $40 output and $0.40 cache read.
- Three runs per setup is a small sample. The live runs used development builds from before this release.
- The raw agents were told not to filter. The `jq`, Lyot CLI and hook agents also had `python3`, and many used it.
- Every agent answered every call correctly, renamed fields included. These runs do not show that Lyot makes agents more accurate.
- No agent saved a Lyot filter in any live run. They ran `lyot try` and then one-off filters or Python, so the live runs do not measure saved filters.

**Twenty calls**

- Opus costs assume the 5-minute cache.
- There were 30 runs. The table shows 24. The other six had the Lyot hook installed, but it never filtered a result, so they do not measure Lyot. They also answered everything correctly.
- The guide for `jq` gives advice comparable to the Lyot skill. It shows how to print one record and reuse a filter, and warns that an empty result can mean a changed schema.
- Six of the twenty checks have nothing to report. The prompt never mentions a schema change. One of the three GPT runs with Lyot answered correctly but did not mention the rename in its notes.
- Each response is under 30 KB, so the raw agents saw all of it.

**Ten calls**

- The Lyot CLI and `jq` ranges do not overlap for tokens, context or cost. The twenty-call test, with a guide for `jq`, did not repeat that lead.
- Only one of the three Lyot CLI agents used a Lyot filter. The others extracted the data in Python after `lyot try`.
- The hook had no filter for one feed. Two of its three agents read that feed in full, so its range is wide.
- Unfiltered is an upper bound. Some hosts, such as Claude Code, shorten shell output over about 30 KB to a preview and a file. All ten responses are larger than that.
- Wall time runs from the first command to the last.

**Calculated**

- Token counts use `o200k_base`. With `cl100k_base` the savings differ by at most 0.1 percentage points.
- `jq` filters are assumed right the first time. On the renamed field `jq` prints nothing and exits 0, and we assume the agent notices for free. Lyot stops with an error, and its total includes the repair.
- By modelled cost on Opus 5.6, Lyot is cheaper than a `jq` filter retyped on every call from call 6 at the latest. By call 100, a `jq` filter saved in a file is cheaper than Lyot on every workload except GitHub runs.

</details>
