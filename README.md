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

```sh
export TYPESAFE_API_KEY=...
cargo run -- src                          # check a directory
cargo run -- --changed origin/main        # only code changed since a git ref
cargo run -- --replay                     # cached judgments only, no API key
cargo run -- eval                         # check the rules against their labeled examples
cargo test                                # no network or API key needed
```

A run sends the matched code to the configured provider. List files that must never be sent under
`privacy.exclude` in `tacit.json`.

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

[samples/orders-api](samples/orders-api) is an ASP.NET Core app with 27 rules to try.

## Checking the rules

`tacit eval` asks the model about every labeled example and compares the score with the label. It
exits with 1 when the model disagrees with a label, and with 2 when a label could not be checked.

GitHub Actions ([ci.yml](.github/workflows/ci.yml)) does this on every push, for the starter rule
and the sample app. So a build fails when a planted mistake is no longer caught, or when correct
code is reported. It needs a repository secret named `TYPESAFE_API_KEY`.

The same question can score a few hundredths differently each time. Judgments are cached between
builds, so only new or changed questions are asked again. Still, leave a clear gap between a rule's
`report` threshold and the scores of its examples.
