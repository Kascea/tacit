# Tacit — handoff

> Context for anyone (human or coding agent) picking up this project. It summarizes design
> discussions held on 2026-12-07 to 2026-12-10. A first working slice exists in this repo; §14 lists
> what is built and what is not.
> Related spec: **Roslint: Custom C# Lint Rules — Architecture Spec**
> (https://claude.ai/artifact/FfvzxSV7RNJLTyq97pvzfS)

## 1. What Tacit is

Tacit is a fast, multi-language CLI that enforces **rules a normal linter can't express**: the
tacit, unwritten conventions that live in senior engineers' heads and in repeated review comments.

- A normal linter checks **how code is written** (syntax, types, patterns).
- Tacit checks **intent**: does this code follow the spirit of a convention, match its own
  comments, respect a design decision?

Each rule is a **question asked about matched code**, answered by a **typed decision model**
(TypeSafe Jev, Microsoft-Decision-1.1, or a local model) with a **calibrated probability**.
Tacit applies thresholds to turn probabilities into findings.

One-line pitch: *"Lint rules for the judgment calls your linter can't make."*

### Why the name

"Tacit knowledge" = knowledge that is understood but never written down. Tacit turns it into
checked rules. Rejected along the way: Gutcheck, Hunch, Verdict, Gavel, Jury, asklint, dmlint,
semlint (taken by an LLM linter), Declint, Sift (taken by a dormant but well-known grep tool and
on Homebrew/AUR/npm), Vet (`go vet`).

**TODO:** check `tacit` availability on crates.io, npm, Homebrew, GitHub. Plan for the command
to be `tacit` even if package names need a suffix (e.g. `tacit-lint`, `@yourorg/tacit`).

## 2. Where it fits

```
Compiler / type checker      → hard errors
Linters (Roslint, Oxlint…)   → deterministic rules, exact
Tacit                        → judgment rules, probabilistic, cheap and fast
LLM / human code review      → open-ended reasoning, final say
```

Tacit is the cheap filter between linters and expensive review. It never replaces deterministic
rules: if a rule can be written for a normal linter, write it there.

## 3. Key decisions so far

| Decision | Choice | Why |
|---|---|---|
| Language | **Rust** (Go was the runner-up) | Single static binary, fast startup on CI agents, embeds ast-grep / tree-sitter natively, same distribution model as Oxlint, Biome, ast-grep |
| Rules | **A question, not a syntax pattern** | One rule works in every language; Tacit, not the rule, knows what a function looks like in each |
| Candidate finding | **ast-grep** (embedded as a library) | Parses many languages for free; also gives rules an optional `match` |
| Judgment | **Typed decision models**, not generative LLMs | Fast (~0.1–0.7 s), very cheap, typed answers with probabilities, no parsing of prose |
| Build integration | **None.** Tacit runs in CI, git hooks, and agent hooks only | Model calls need network, cost money, and aren't fully deterministic; builds must stay offline and reproducible |
| Default severity | **Advisory** (comments, annotations) | Measured precision is ~75%; failing builds needs opt-in per rule |
| Output style | **Mirror Oxlint** (formats, flags, summary line) | Familiar to users; see §7 |

## 4. How a run works

1. **Load rules** from `tacit/rules/*.yaml` (or a configured path).
2. **Find candidates**: the functions, files or matches each rule asks about (§5).
3. **Scope** with `--changed <git-ref>` to keep only candidates on changed lines (default in PRs).
4. **Cache lookup**: key = hash(model version + question + candidate state). Hits reuse the stored
   verdict, so unchanged code always gets the same answer.
5. **Ask the model**: batch all questions about the same state into one call; respect budget
   (`maxCandidates`, `maxCostUsd`); retries and concurrency handled internally.
6. **Decide** per rule thresholds:
   - `score ≥ report`   → finding (warning, or error if the rule opts in);
   - `escalate ≤ score < report` → "to review" (needs a human; optionally hand to an LLM);
   - below `escalate`   → dropped.
   Always store the raw probabilities with the verdict.
7. **Report** in the requested format; exit code per the warning flags (§7).

## 5. Rule format

A rule is a YAML file with a question. This is a complete rule, and it runs on every language:

```yaml
id: swallowed-errors
question: Does `code` catch an error and then ignore it?
```

Everything else is optional:

| Field | Default | Meaning |
|---|---|---|
| `check` | `function` | What the question is asked about: `function`, `commented-function`, `file`, or `match` |
| `files` | all | Only files matching these globs, e.g. `["src/Api/**"]` |
| `languages` | all | Only these languages |
| `match` | none | An [ast-grep rule](https://ast-grep.github.io/reference/yaml.html): only ask where it matches |
| `message` | the question | Text shown in reports |
| `report`, `escalate` | 0.85, 0.6 | Thresholds (§4) |
| `severity` | `warning` | Or `error` (opt-in) |
| `examples` | none | Labeled files, relative to the rule file (§6) |

The question can refer to what the model is sent: `code` always, `comment` when a function has a
comment above it or a docstring, and `match` when a `match` picked a spot inside the code.

**Languages.** `function` and `commented-function` work in Bash, C, C++, C#, Dart, Elixir, Go,
Haskell, Java, JavaScript, Kotlin, Lua, PHP, Python, Ruby, Rust, Scala, Solidity, Swift, TypeScript,
TSX and Zig. `file` works on any text file, including ones Tacit cannot parse (SQL, Dockerfiles,
Markdown); it needs `files` or `languages` so that a rule cannot send the whole project by accident.

`match` is the one language-specific part, because syntax node names differ between languages. It
is for saving calls or pointing at an exact line, and it must be used together with `languages`:

```yaml
id: magic-discount
question: Does `match` hard-code a business rule that belongs in configuration?
languages: [csharp]
files: ["src/Api/**"]
match: { kind: if_statement }
```

Rule-writing guidance:
- One question, about one thing, phrased so "yes" = violation.
- Always add an "unclear"/"cannot tell" path where inputs may be thin (decision models always pick an answer).
- Every rule needs labeled examples that fire and that don't; thresholds are chosen with `tacit eval`.

## 6. Example test

A rule's test is its labeled examples. The starter rule is the same for every language:

```yaml
# tacit/rules/comment-matches-code.yaml
id: comment-matches-code
question: Does `comment` claim something that is not true of `code`?
check: commented-function
message: The comment on this function may not match what it does
examples:
  - { file: examples/stale-comment.ts, expect: report }
  - { file: examples/stale-comment.py, expect: report }
  - { file: examples/stale-comment.cs, expect: report }
  - { file: examples/accurate-comment.ts, expect: pass }
  - { file: examples/accurate-comment.py, expect: pass }
  - { file: examples/accurate-comment.cs, expect: pass }
```

Each pair differs only in the order of the maths:

```python
# examples/stale-comment.py → expect: report
def order_total(subtotal: float, tax_rate: float) -> float:
    """Applies the 10% loyalty discount before tax."""
    taxed = subtotal * (1 + tax_rate)
    return taxed * 0.9

# examples/accurate-comment.py → expect: pass
def order_total(subtotal: float, tax_rate: float) -> float:
    """Applies the 10% loyalty discount before tax."""
    discounted = subtotal * 0.9
    return discounted * (1 + tax_rate)
```

`crates/tacit-cli/tests/comment_matches_code.rs` runs the real `tacit` binary on them. Only the
model is replaced, by a local HTTP server that speaks the TypeSafe API, so `cargo test` needs no
network and no API key. The core of it:

```rust
#[test]
fn reports_stale_comments_and_passes_accurate_ones_in_every_language() {
    // Stands in for the model: the stale examples tax first, then discount.
    let model = FakeModel::start(|state| {
        let code = state["code"].as_str().unwrap();
        if code.contains("taxed * 0.9") { 0.91 } else { 0.08 }
    });
    let project = project(); // a temporary project with the rule and its examples

    let output = tacit(project.path(), &["--format", "json"], Some(&model));
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let findings = report["findings"].as_array().unwrap();
    let reported: Vec<&str> = findings.iter().map(|finding| finding["file"].as_str().unwrap()).collect();
    assert_eq!(
        reported,
        ["src/stale-comment.cs", "src/stale-comment.py", "src/stale-comment.ts"]
    );
}
```

This proves the pipeline (matching, what is sent, thresholds, output), **not the question**: the
stand-in decides the scores. Whether a real model agrees with the labels is what `tacit eval` (§7)
is for. Another test checks that every rule has examples of both kinds and that Tacit finds exactly
one piece of code to ask about in each.

## 7. CLI and output (Oxlint-style)

Formats (same names as Oxlint): `default`, `stylish`, `unix`, `json`, `sarif`, `github`,
`gitlab`, `junit`, `checkstyle`, `agent`, plus **`azure`** (Azure DevOps logging commands).

Flags borrowed from Oxlint: `--format/-f`, `--deny-warnings`, `--max-warnings N`, `--quiet`,
`--silent`. Tacit-specific: `--changed <ref>`, `--replay` (judge from cache only, no API key),
`--budget-usd`, `--provider`, `--model`.

Default output (code frames via the `miette` crate):

```
  ⚠ tacit(comment-matches-code): The comment above this method may not match what it does
    ╭─[src/Orders/OrderService.cs:41:5]
 40 │     /// Applies the loyalty discount before tax.
 41 │     public decimal CalculateDiscount(Order order)
    ·                    ─────────────────
 42 │     {
    ╰────
  help: score 0.91 (reports at ≥ 0.85) · jev-1.13.0

  ? tacit(thin-controllers): This controller may contain business logic that belongs in a service
    ╭─[src/Api/OrdersController.cs:58:9]
 58 │         if (customer.Tier == "Gold") total -= 10;
    ·         ──────────────────────────────────────────
    ╰────
  help: score 0.72, below report (0.85) but above escalate (0.60): needs a person to look

Found 1 warning, 0 errors and 1 to review.
Finished in 1.8s on 214 files with 18 rules · 37 candidates judged (29 cached) · jev-1.13.0 · ~$0.002
```

`⚠`/`×` = warning/error as in Oxlint; `?` = "to review" (middle band).

Other formats:

```
::warning file=src/Orders/OrderService.cs,line=41,col=5,title=tacit(comment-matches-code)::The comment above this method may not match what it does (score 0.91)
##vso[task.logissue type=warning;sourcepath=src/Orders/OrderService.cs;linenumber=41;columnnumber=5;code=comment-matches-code]The comment above this method may not match what it does (score 0.91)
```

Extra commands:
- `tacit eval <rule>`: run a rule against its labeled examples; report precision/recall per threshold. Re-run on every model upgrade.
- `tacit explain <finding>`: show exactly what was sent to the model and the full probabilities.
- `tacit init`: scaffold config + starter rules.

## 8. Configuration (`tacit.json` or `tacit.yaml`, committed)

```json
{
  "provider": "typesafe",                  // "typesafe" | "foundry" | "laya"
  "model": "jev-1.13.0",                   // always pinned, never "latest"
  "rules": "tacit/rules",
  "budget": { "maxCandidates": 200, "maxCostUsd": 0.50 },
  "overrides": {
    "thin-controllers": { "report": 0.9 },
    "comment-matches-code": { "enabled": false }
  },
  "privacy": {
    "exclude": ["src/Payments/**"],        // never sent to a model
    "redactStringLiterals": true
  },
  "cache": ".tacit/judgments"
}
```

API keys come only from environment variables (e.g. `TYPESAFE_API_KEY`, Foundry credentials),
never from the config file.

## 9. Providers

| Provider | Notes |
|---|---|
| **TypeSafe Jev** | Category-defining "System One" model (early access 15 Sep 2026). Hosted API. Official SDKs are Python and JS only; the HTTP API is simple to call from Rust |
| **Microsoft-Decision-1.1** | GA 17 Nov 2026 in Microsoft Foundry, OpenRouter, Vercel. Uses the same System One API shape, so one client covers both. No rationales |
| **Laya (local)** | Open-weights (Apache-2.0) Jev-like model with a compatible local server. The only option where **code never leaves your network**; also needed for fork PRs without secrets |

Design for a provider trait from day one; pin model versions in config.

## 10. CI integration

- **GitHub Actions:** an action (`yourorg/tacit-action`) downloads the binary for the runner and runs it; upload SARIF or use `--format github`.
- **Azure DevOps:** a pipeline template or marketplace task; `--format azure` for build-summary issues, plus optional PR comment threads via the Azure DevOps REST API.
- Run Tacit as its **own job**, separate from build/test, so a model outage never blocks merges.
- Cache `.tacit/judgments` between runs (`actions/cache` or Azure Pipelines `Cache@2`).
- **Fork PRs** get no secrets: fall back to `--replay` (cache only) or a local Laya model.

GitHub Actions sketch:

```yaml
tacit:
  if: github.event_name == 'pull_request'
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
      with: { fetch-depth: 0 }
    - uses: actions/cache@v4
      with:
        path: .tacit/judgments
        key: tacit-${{ github.base_ref }}-${{ github.sha }}
        restore-keys: tacit-${{ github.base_ref }}-
    - uses: yourorg/tacit-action@v1
      with:
        args: --changed origin/${{ github.base_ref }} --format github
      env:
        TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
```

## 11. Distribution

- No crates.io crate is required for a binary tool.
- Build and release with **cargo-dist**: per-platform binaries on GitHub Releases, checksums, shell/PowerShell installers.
- Optional npm wrapper (the Oxlint/Biome pattern) under a scoped name if `tacit` is taken.
- Package name and binary name are independent in Cargo (`[package] name = "tacit-lint"`, `[[bin]] name = "tacit"`).

## 12. Prior art and evidence

Closest existing tool: **mizchi/jev-lint** (MIT, ~125 stars, Node 24+/TypeScript). It already does
ast-grep matcher + one question + Jev probability + per-rule threshold, with caching by rule and
code content, diff-only `review --base main`, GitHub annotations, git hooks, and ~100 rules with
fixtures. Gaps vs Tacit: Node runtime instead of a single binary, Jev only (Clef experimental),
no local model, SARIF/JSON/Azure DevOps not mentioned. Its author
reports roughly one finding in five was wrong on his repo.

Others:
- **ckorhonen/jev-lint**: coding-agent hook; sends each edit to Jev for a yes/no per rule (no ast-grep).
- **Continue checks, prosecheck, llmlint, lentil**: natural-language rules judged by LLMs.
- **Semgrep Assistant / Multimodal**: deterministic finder + AI verifier ("memories" for known false positives). The pattern Tacit follows.

Evidence on decision models for code review:
- One backtest of Jev as a pre-review step (12 house rules, 30 PRs): ~75% precision, ~21% recall, ~$0.005 per PR.
- Pydantic's code-review benchmark: Microsoft-Decision-1.1 scored 74.5% (8th of 19 decision models), ~0.39 s median per case.
- Not deterministic: a study saw 4 of 510 labels change on identical repeats; scores near cutoffs drift by a few hundredths. Caching and pinned versions mitigate this.

## 13. Open questions

1. **Build or contribute?** Contributing SARIF/Azure output and providers to mizchi/jev-lint may beat building from scratch, at the cost of staying on Node.
2. Final name availability (§1).
3. Default provider, and whether code may be sent to an external API at all (security/legal review).
4. Whether "to review" findings go to a human queue, an LLM for explanation, or both.
5. Which first rules deliver real value on our codebases (mine past PR review comments).

## 14. Status and next steps

Built: Rust workspace (`tacit-core`, `tacit-providers`, `tacit-cli`); language-independent rules,
overrides and optional ast-grep matching; `--changed`; judgment cache and `--replay`; budgets; the TypeSafe provider; thresholds;
`default`, `github` and `json` output; exit codes (0 fine, 1 failing findings, 2 Tacit could not
judge everything because a call failed, or could not run).

Not built yet, in suggested order:

1. `tacit eval`, before relying on any rule. No rule has been run against a real model yet.
2. Try 3–5 hand-written rules on one real repo, next to `npx -y jev-lint review --base main`.
   Record precision and usefulness, then settle build vs contribute (§13).
3. `privacy.redactStringLiterals`. Tacit refuses to run when it is on, rather than send strings
   it was told to redact.
4. The `foundry` and `laya` providers, the other output formats, `tacit explain`, `tacit init`.
5. Release builds and CI templates (§10, §11).

## 15. Sources

- mizchi/jev-lint: https://github.com/mizchi/jev-lint
- ckorhonen/jev-lint: https://github.com/ckorhonen/jev-lint
- Microsoft-Decision-1.1 in Foundry: https://learn.microsoft.com/en-us/azure/foundry/foundry-models/how-to/use-foundry-models-microsoft-decision
- Jev for cheaper code reviews (backtest): https://rachgould.substack.com/p/using-jev-for-cheaper-code-reviews
- Pydantic decision-model code-review results: https://pydantic.dev/models/list/microsoft-decision-1.1/code_review/
- Typed decision models evidence audit (non-determinism): https://arxiv.org/pdf/2609.32160
- Semgrep Assistant overview: https://semgrep.dev/products/semgrep-code/assistant
- Oxlint output formats: https://oxc.rs/docs/guide/usage/linter/output-formats
- ast-grep rule reference: https://ast-grep.github.io/reference/yaml.html
