# Tacit

Lint rules for the judgment calls your linter can't make.

Each rule is a yes-or-no question written in YAML. Tacit asks a decision model that question about your files and reports the problems it finds, at the line where it found them.

```yaml
id: swallowed-errors
question: Does `code` catch an error and then ignore it?
```

## 1. Install

Tacit runs on macOS and Linux. You don't need Rust.

```sh
curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh
tacit --version
```

## 2. Set up your project

From your project's root folder:

```sh
tacit init --provider typesafe
echo 'TYPESAFE_API_KEY=your-key' >> .env
```

This creates a starter `tacit.yaml` and adds `.tacit/` and `.env` to `.gitignore`.

## 3. Run

```sh
tacit check                        # check every file
tacit check --changed origin/main  # check only files changed since main
```

Findings are warnings unless a rule sets `severity: error`.

## 4. Write your own rules

Add rules to `tacit.yaml`. Phrase each question so that "yes" means there is a problem:

```yaml
provider: typesafe
model: jev-1.13.0

rules:
  - id: swallowed-errors
    question: Does `code` catch an error and then ignore it?
    severity: error
```

[tacit.schema.json](tacit.schema.json) lists every setting and rule field. For a working example with 29 rules, see [samples/orders-api](samples/orders-api).

## 5. Add it to CI (optional)

On GitHub, add your key as a repository secret named `TYPESAFE_API_KEY`, then save this as `.github/workflows/tacit.yml`:

```yaml
on: pull_request

jobs:
  tacit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: Kascea/tacit@v0.3.0
        with:
          args: --changed origin/${{ github.base_ref }}
        env:
          TYPESAFE_API_KEY: ${{ secrets.TYPESAFE_API_KEY }}
```

## License

[MIT](LICENSE)
