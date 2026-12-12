# Tacit

Lint rules for the judgment calls your linter can't make.

A rule is a question in a YAML file. This one is complete, and it works on any text file: code
in any language, Markdown, config:

```yaml
id: swallowed-errors
question: Does `code` catch an error and then ignore it?
```

Tacit asks a decision model the question about every file and reports the answers that score high
enough, at the line the model points to. The answers are judgments, not proofs, so findings are
warnings by default.

## Install

Tacit is a single binary, so Rust is not needed. There are builds for macOS (Apple silicon and
Intel) and Linux (x64 and arm64). The Linux builds need glibc 2.35 or newer, such as Ubuntu 22.04.
There is no Windows build yet.

### On your machine

1. Install the latest release:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh
   ```

   [install.sh](install.sh) downloads the build for your system, checks it against the release's
   checksums and installs it to `/usr/local/bin`. It asks for your password if that needs `sudo`.

2. Check that it works:

   ```sh
   tacit --version
   ```

To install a particular version, or to install somewhere `sudo` is not needed:

```sh
curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.2.0
curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | TACIT_INSTALL_DIR=~/.local/bin sh
```

To update, run the install command again. To uninstall, delete the `tacit` file it installed.

To install by hand, download the `.tar.gz` for your system from the
[releases](https://github.com/Kascea/tacit/releases), extract it, and move `tacit` to a directory
on your `PATH`.

### In CI

Use the [GitHub Action](#github-actions) on GitHub, and the install script in
[Azure Pipelines](#azure-pipelines) and anywhere else.

## Run

Start in your project's root folder:

```sh
tacit init --provider typesafe            # writes a starter tacit.yaml, and adds .tacit/ and .env to .gitignore
echo 'TYPESAFE_API_KEY=...' >> .env       # your provider's key
```

### Providers

A provider serves the decision model. There is no default: `tacit.yaml` must name one, and
`tacit init` asks for one. All three speak the same System One API, so a rule works unchanged with
any of them; only the answers, the price and the largest file differ. Use `tacit eval` to compare
them on your own rules before you switch.

| `provider` | `model` | Environment | Price per million input tokens | Largest request |
|---|---|---|---|---|
| `typesafe` | TypeSafe's Jev, a pinned version such as `jev-1.13.0` | `TYPESAFE_API_KEY` | $0.042 | 64,000 tokens, or 262,000 with `longContext` |
| `cloudflare` | Cloudflare's `clef`, `clef-2`, `clef-flash` or `clef-omni` | `CLOUDFLARE_API_TOKEN`, a token with Workers AI permission, and `CLOUDFLARE_ACCOUNT_ID` | $0.24 (`clef`, `clef-2`), $0.15 (`clef-omni`), $0.038 (`clef-flash`) | 65,536 tokens (`clef-flash` 24,576, `clef-omni` 64,000) |
| `foundry` | the name of your Microsoft-Decision-1.1 deployment on Azure AI Foundry | `AZURE_FOUNDRY_ENDPOINT`, the resource endpoint from the deployment's page, and `AZURE_FOUNDRY_API_KEY` | $0.042 | 32,767 tokens |

```yaml
provider: cloudflare
model: clef-2
```

`--provider` and `--model` on the command line override `tacit.yaml` for one run. Addresses and
keys only come from the environment, never from `tacit.yaml`, so a pull request cannot send your
key or your code anywhere else. When a variable the provider needs is missing, or the provider
refuses the key, Tacit names the variable and exits with code 2 without judging anything.

Tacit reads the variables from the nearest `.env`, in the current folder or a folder above it.
Variables already set in the environment win over the file, so CI keeps passing them from secrets
and needs no `.env`. Judgments are cached per provider and model, so switching never reuses
another model's answers.

Then run it anywhere in your project. Tacit uses the nearest `tacit.yaml` with settings, in the
current folder or a folder above it:

```sh
tacit check                               # check everything
tacit check src                           # check a directory
tacit check --changed origin/main         # only code changed since a git ref
tacit check --replay                      # cached judgments only, no API key
tacit check --no-cache                    # ask the model again, ignoring cached judgments
tacit check --coverage                    # also list every file that was not asked about, and why
tacit eval                                # check the rules against their labeled examples
```

A run sends each file a rule applies to to the provider. List files that must never be sent under
`privacy.exclude` in `tacit.yaml`.

### What a run does

1. **Find.** Every text file that a rule's `files` and `languages` allow is asked about whole.
   Binary files, `privacy.exclude` and files no rule applies to are skipped, and every run says
   how many, so a clean run never hides files that were not checked.
2. **Judge.** One yes-or-no question per rule and file. Questions about the same file share one
   request, and up to 10 requests run at once (`maxParallelism`).
3. **Locate.** For each finding only, a second question asks which line of the file is the
   evidence. The lines are offered numbered, so the model picks one rather than writing a
   location. In files over 255 lines it first picks a block of lines, then a line in it.
4. **Report.** Findings are grouped by rule: errors first, then warnings, then the ones the model
   was unsure about, for a person to look at. Each rule shows its id and message once, then every
   place it was found, with the line marked, and two percentages: `problem`, how likely the model
   thinks the rule is broken, which decides error, warning or review; and `this line`, how likely
   the problem is on that line rather than another. Other lines the model gave at least 20% are
   listed after it. The run ends with the tokens it used and their cost.

With TypeSafe a request holds at most 64,000 tokens (about 190 KB of code); other providers'
limits are in [Providers](#providers). Larger files are not sent: the run lists them as too large
to judge, without failing. With TypeSafe, `longContext: true` raises the limit to 262,000 tokens,
but accuracy falls as the request grows, so prefer narrowing the rule with `files` or
`check: function`.

The output is the same everywhere. Colors are on in terminals and in CI; set `NO_COLOR=1` to turn
them off.

## Run in CI

The exit code decides whether the build passes:

| Exit code | Meaning |
|---|---|
| 0 | Nothing that should fail the build. Warnings alone do not |
| 1 | A rule with `severity: error` reported something, or there were warnings and `--deny-warnings` is set |
| 2 | Tacit could not do its job, for example because the API key is missing or a model call failed |

### GitHub Actions

1. Add your TypeSafe API key as a repository secret named `TYPESAFE_API_KEY`: **Settings** →
   **Secrets and variables** → **Actions** → **New repository secret**.
2. Add this workflow as `.github/workflows/tacit.yml`. It checks the code each pull request
   changes:

```yaml
on: pull_request

jobs:
  tacit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0 # --changed needs the history
      - uses: Kascea/tacit@v0.2.0
        with:
          args: --changed origin/${{ github.base_ref }} --deny-warnings
        env:
          TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
```

The action runs on Linux and macOS runners, and installs the Tacit version it is tagged with: to
update Tacit, change `@v0.2.0`. `args` takes anything the command line does. Set
`working-directory` if `tacit.yaml` is not at the root of the repository.

The action keeps judgments between runs in the GitHub Actions cache, so a run only pays for files
that changed since the last one. A pull request starts from its base branch's judgments, and each
push to it from the ones its last push saved. Judgments are saved even when Tacit fails the job, so
findings do not make the next push ask about everything again. The cache is stored by GitHub, not
on the runner, so any runner can use it, on Linux or macOS. Jobs that run at once, as in a matrix,
each save their own, and the next run starts from the newest. Set `cache: false` to ask about every
file on every run, and `cache-path` if `cache` in `tacit.yaml` moves the judgments.

With another provider, add its variables from [Providers](#providers) as secrets and pass each
one under `env` the same way, such as `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.

GitHub does not give secrets to pull requests from forks, so the job fails with exit code 2 there.

### Azure Pipelines

1. Add your TypeSafe API key as a pipeline variable named `TYPESAFE_API_KEY`: edit the pipeline,
   choose **Variables**, and tick **Keep this value secret**.
2. Add these steps to the pipeline that runs for pull requests. With Azure Repos, that is the
   pipeline in the target branch's **Build validation** policy.

```yaml
steps:
  - checkout: self
    fetchDepth: 0 # --changed needs the history
  - bash: |
      set -eo pipefail
      curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.2.0
      tacit check --changed "origin/${SYSTEM_PULLREQUEST_TARGETBRANCH#refs/heads/}" --deny-warnings
    displayName: Tacit
    env:
      TYPESAFE_API_KEY: $(TYPESAFE_API_KEY) # secret variables must be passed in by name
```

The agent needs Linux or macOS. To update Tacit, change `v0.2.0`.

## Rules

One file, `tacit.yaml`, holds the settings and the rules:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/Kascea/tacit/main/tacit.schema.json
provider: typesafe                        # typesafe, cloudflare or foundry
model: jev-1.13.0                         # always a pinned version
maxCostUsd: 0.50                          # stop before a run would cost more
maxParallelism: 10                        # requests to the model at once
longContext: false                        # typesafe only: true allows files up to 262,000 tokens
privacy:
  exclude: ['**/secrets/**']              # never sent to a model
cache: .tacit/judgments                   # where judgments are kept

rules:
  - id: swallowed-errors
    question: Does `code` catch an error and then ignore it?

  - id: timeouts-on-outgoing-calls
    question: Can the call in `match` wait forever?
    message: This call may wait forever
    languages: [csharp]
    files: ['**/Infrastructure/**']
    match: { kind: await_expression, regex: '\.(Read|Send)\w*Async\(' }
    examples:
      - { file: src/WarehouseClient.cs, in: ReserveAsync, expect: report }
      - { file: src/WarehouseClient.cs, in: ReleaseAsync, expect: pass }
```

`provider` and `model` are required, and so are each rule's `id` and `question`. Phrase the
question so that "yes" means there is a problem. The first line lets editors with YAML support,
such as VS Code with the Red Hat YAML extension, complete fields and flag mistakes as you type.
[tacit.schema.json](tacit.schema.json) is that schema; the tables below cover the same fields.

Settings go only in the top-level `tacit.yaml`:

| Setting | Default | Meaning |
|---|---|---|
| `provider` | required | `typesafe`, `cloudflare` or `foundry`; see [Providers](#providers) |
| `model` | required | The provider's model; see [Providers](#providers) |
| `maxCostUsd` | 0.50 | Stop asking before a run would cost more than this many US dollars |
| `maxParallelism` | 10 | The most requests to the model at once. Lower it if the provider rate-limits you |
| `longContext` | `false` | `typesafe` only: allow requests of up to 262,000 tokens instead of 64,000 |
| `privacy.exclude` | none | Globs of files that are never sent to a model |
| `cache` | `.tacit/judgments` | Where judgments are cached, relative to the `tacit.yaml` |
| `rules` | none | The rules, with the fields below |

A request that is rate-limited (HTTP 429), fails on the server (5xx) or cannot connect is tried
up to 4 times, waiting as long as the provider's `Retry-After` asks, up to 30 seconds.

Each rule:

| Rule field | Default | Meaning |
|---|---|---|
| `id` | required | A name for the rule, unique in the project |
| `question` | required | Asked about each `code`; "yes" means there is a problem |
| `check` | `file` | What `code` is: the whole `file`, each `function` (with the comment above it), or each `match` |
| `files` | all | Only files matching these globs |
| `languages` | all | Only these languages |
| `match` | none | An [ast-grep rule](https://ast-grep.github.io/reference/yaml.html): only ask where it matches. Needs `languages` |
| `message` | the question | Text shown in reports |
| `report` | 0.85 | Report scores from here up |
| `escalate` | 0.6 | Scores from here up to `report` need a person to look |
| `severity` | `warning` | Or `error`, which fails the run |
| `examples` | none | Labeled code: `file`, optionally `in` (a function or type), and `expect: report` or `pass` |

Paths in `files`, `examples` and `privacy.exclude` are relative to the folder of the `tacit.yaml`
they are in.

The question can refer to what the model is sent: `code`, `file` (its path), `language` (when
Tacit knows it) and `match` (the matched spot, when `code` is larger). With a `match`, a finding
stays within the matched code. The matched spot is sent with the question rather than with the
code, so a file with many matches is still sent once for all of its rules.

Tacit has no rules built in, and no code for any one rule: everything a rule does is in its YAML.
`check: function` and `match` only narrow what is sent, for questions about one function or one
spot. They need a language Tacit can parse.

[samples/orders-api](samples/orders-api) is an ASP.NET Core app with 29 rules to try.

### Rules for one folder

A `tacit.yaml` in a subfolder holds rules that only apply inside that folder. It has only `rules:`,
because the settings belong to the top-level one:

```yaml
# services/payments/tacit.yaml
rules:
  - id: amounts-use-decimal
    question: Does `code` store an amount of money in a floating-point number?
    files: ['**/*.cs']                    # relative to services/payments
```

Tacit loads every `tacit.yaml` in the project, so running it from any folder applies the same
rules. Rule ids must be unique across all of them. A subfolder whose `tacit.yaml` has its own
`model` is a separate project, and is not checked from the folders above it.

### Mistakes in tacit.yaml

Tacit checks every `tacit.yaml` before it sends anything. It stops at the first mistake, shows it
at its line with what was expected, and exits with code 2:

```
tacit: tacit.yaml: line 8 column 5: unknown field `severty`, expected one of id, question, check, files, languages, match, message, report, escalate, severity, examples
 --> tacit.yaml:8:5
  |
6 |   - id: b
7 |     question: Q?
8 |     severty: error
  |     ^ unknown field `severty`, expected one of id, question, check, files, languages, match, message, report, escalate, severity, examples
```

## Checking the rules

`tacit eval` asks the model about every labeled example and compares the score with the label.
A label with `in` must also be found at a line inside that function or type. It exits with 1 when the model disagrees with a label, and with 2 when a label could not be checked.

GitHub Actions ([ci.yml](.github/workflows/ci.yml)) does this on every push, for the starter rule
and the sample app. So a build fails when a planted mistake is no longer caught, or when correct
code is reported. It needs a repository secret named `TYPESAFE_API_KEY`.

The same question can score a few hundredths differently each time. Judgments are cached between
builds, so only new or changed questions are asked again. `--no-cache` asks every question again and saves
the new answers over the old; to throw the cache away, delete `.tacit/judgments` (or the folder
`cache` names in `tacit.yaml`). Still, leave a clear gap between a rule's
`report` threshold and the scores of its examples.

## Working on Tacit

```sh
cargo run -- eval                         # build and run in one step
cargo test                                # no network or API key needed
```

To release a version, set it in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit both,
and push a matching tag such as `v0.1.0`. [release.yml](.github/workflows/release.yml) builds and
publishes the binaries.
