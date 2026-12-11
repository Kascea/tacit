# Tacit

Lint rules for the judgment calls your linter can't make.

A rule is a question in a YAML file. This one is complete, and it works in every language Tacit
can parse:

```yaml
id: swallowed-errors
question: Does `code` catch an error and then ignore it?
```

Tacit asks a decision model the question about every function (or file) and reports the answers
that score high enough. The answers are judgments, not proofs, so findings are warnings by default.

## Install

Tacit is a single binary; Rust is not needed:

```sh
curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh
```

[install.sh](install.sh) downloads the latest release, verifies its checksum and installs it to
`/usr/local/bin`, with `sudo` if needed. Set `TACIT_INSTALL_DIR` on the `sh` command to use another
directory. Add `-s -- v0.1.1` after `sh` to install that version. You can also download a binary
yourself from the [releases](https://github.com/Kascea/tacit/releases).

There are builds for `macos-arm64` (Apple silicon), `macos-x64` (Intel), `linux-x64` and
`linux-arm64`. The Linux ones need glibc 2.35 or newer, such as Ubuntu 22.04.

## Run

Run it in the directory that holds your `tacit.json`:

```sh
export TYPESAFE_API_KEY=...
tacit                                     # check everything
tacit src                                 # check a directory
tacit --changed origin/main               # only code changed since a git ref
tacit --replay                            # cached judgments only, no API key
tacit eval                                # check the rules against their labeled examples
```

A run sends the matched code to the configured provider. List files that must never be sent under
`privacy.exclude` in `tacit.json`.

The output is the same everywhere. Colors are on in terminals and in CI; set `NO_COLOR=1` to turn
them off.

## Run in CI

The exit code decides whether the build passes:

| Exit code | Meaning |
|---|---|
| 0 | Nothing that should fail the build. Warnings alone do not |
| 1 | A rule with `severity: error` reported something, or there were warnings and `--deny-warnings` is set |
| 2 | Tacit could not do its job, for example because the API key is missing or a model call failed |

This GitHub Actions job checks the code a pull request changes. It needs a repository secret named
`TYPESAFE_API_KEY`.

```yaml
on: pull_request

jobs:
  tacit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0 # --changed needs the history
      - uses: Kascea/tacit@v0.1.1
        with:
          args: --changed origin/${{ github.base_ref }} --deny-warnings
        env:
          TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
```

The action runs on Linux and macOS, and installs the Tacit version it is tagged with. `args` takes
anything the command line does. Set `working-directory` if `tacit.json` is not at the root.

GitHub does not give secrets to pull requests from forks, so the job fails with exit code 2 there.

In Azure Pipelines, add these steps to a pipeline that runs on pull requests, with a secret variable
named `TYPESAFE_API_KEY`:

```yaml
steps:
  - checkout: self
    fetchDepth: 0 # --changed needs the history
  - bash: |
      set -eo pipefail
      curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.1.1
      tacit --changed "origin/${SYSTEM_PULLREQUEST_TARGETBRANCH#refs/heads/}" --deny-warnings
    displayName: Tacit
    env:
      TYPESAFE_API_KEY: $(TYPESAFE_API_KEY)
```

## Rules

Rules live in `tacit/rules`, one YAML file each. Only `id` and `question` are required. Phrase the
question so that "yes" means there is a problem.

| Field | Default | Meaning |
|---|---|---|
| `check` | `function` | What to ask about: `function`, `commented-function`, `file`, or `match` |
| `files` | all | Only files matching these globs |
| `languages` | all | Only these languages |
| `match` | none | An [ast-grep rule](https://ast-grep.github.io/reference/yaml.html): only ask where it matches. Needs `languages` |
| `message` | the question | Text shown in reports |
| `report` | 0.85 | Report scores from here up |
| `escalate` | 0.6 | Scores from here up to `report` need a person to look |
| `severity` | `warning` | Or `error`, which fails the run |
| `examples` | none | Labeled code: `file`, optionally `in` (a function or type), and `expect: report` or `pass` |

The question can refer to what the model is sent: `code`, `comment` (above a function, or its
docstring) and `match` (the matched spot, when `code` is larger).

[samples/orders-api](samples/orders-api) is an ASP.NET Core app with 28 rules to try.

## Checking the rules

`tacit eval` asks the model about every labeled example and compares the score with the label. It
exits with 1 when the model disagrees with a label, and with 2 when a label could not be checked.

GitHub Actions ([ci.yml](.github/workflows/ci.yml)) does this on every push, for the starter rule
and the sample app. So a build fails when a planted mistake is no longer caught, or when correct
code is reported. It needs a repository secret named `TYPESAFE_API_KEY`.

The same question can score a few hundredths differently each time. Judgments are cached between
builds, so only new or changed questions are asked again. Still, leave a clear gap between a rule's
`report` threshold and the scores of its examples.

## Working on Tacit

```sh
cargo run -- eval                         # build and run in one step
cargo test                                # no network or API key needed
```

To release a version, set it in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit both,
and push a matching tag such as `v0.1.0`. [release.yml](.github/workflows/release.yml) builds and
publishes the binaries.
