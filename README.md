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
cargo test                                # no network or API key needed
```

A run sends the matched code to the configured provider. List files that must never be sent under
`privacy.exclude` in `tacit.json`.

Rules live in `tacit/rules`. The design, the rule format, an example test and the current status are
in [tacit-handoff.md](tacit-handoff.md).
