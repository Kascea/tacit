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
curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.1.1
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
      - uses: Kascea/tacit@v0.1.1
        with:
          args: --changed origin/${{ github.base_ref }} --deny-warnings
        env:
          TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
```

The action runs on Linux and macOS runners, and installs the Tacit version it is tagged with: to
update Tacit, change `@v0.1.1`. `args` takes anything the command line does. Set
`working-directory` if `tacit.json` is not at the root of the repository.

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
      curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.1.1
      tacit --changed "origin/${SYSTEM_PULLREQUEST_TARGETBRANCH#refs/heads/}" --deny-warnings
    displayName: Tacit
    env:
      TYPESAFE_API_KEY: $(TYPESAFE_API_KEY) # secret variables must be passed in by name
```

The agent needs Linux or macOS. To update Tacit, change `v0.1.1`.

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
