use std::fmt::Write;
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use tacit::candidate::Candidate;
use tacit::finder::Skipped;
use tacit::run::{Finding, NotJudged, Outcome, Report};

pub struct Summary<'a> {
    pub files: usize,
    pub rules: usize,
    pub model: &'a str,
    pub elapsed: Duration,
    /// Files no question was asked about, and why.
    pub skipped: &'a [(String, Skipped)],
    /// List every file that was not asked about, not only how many.
    pub coverage: bool,
}

/// The same output everywhere: in a terminal, in CI and in a file. Findings
/// are grouped by outcome, then by rule, with a block for each rule.
pub fn render(
    findings: &[Finding],
    report: &Report,
    candidates: &[Candidate],
    summary: &Summary,
    root: &Path,
    quiet: bool,
) -> Result<String> {
    let style = Style::detect();
    let mut shown: Vec<&Finding> = findings
        .iter()
        .filter(|finding| !quiet || finding.outcome == Outcome::Error)
        .collect();
    shown.sort_by_key(|finding| (rank(finding.outcome), &finding.rule));

    let mut out = String::new();
    for group in shown.chunk_by(|a, b| a.rule == b.rule && a.outcome == b.outcome) {
        write_rule(&mut out, group, root, &style)?;
    }
    if !shown.is_empty() {
        out.push_str(&rule_line(&style));
        out.push_str("\n\n");
    }
    Ok(out + &summary_lines(findings, report, candidates, summary))
}

const WIDTH: usize = 80;

fn rule_line(style: &Style) -> String {
    style.dim(&"─".repeat(WIDTH))
}

fn rank(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Error => 0,
        Outcome::Warning => 1,
        Outcome::Review => 2,
    }
}

/// One rule's block: a line across, the outcome and rule, its message, and
/// then each place it was found.
fn write_rule(out: &mut String, group: &[&Finding], root: &Path, style: &Style) -> Result<()> {
    let first = group[0];
    let label = match first.outcome {
        Outcome::Error => style.paint("1;31", "ERROR"),
        Outcome::Warning => style.paint("1;33", "WARNING"),
        Outcome::Review => style.paint("1;36", "REVIEW"),
    };
    let _ = writeln!(out, "{}", rule_line(style));
    let _ = writeln!(out, "{label}  {}", style.paint("1", &first.rule));
    let _ = writeln!(out, "{}", first.message);
    if first.outcome == Outcome::Review {
        let _ = writeln!(
            out,
            "{}",
            style.dim("The model was unsure about these. A person should look.")
        );
    }
    for finding in group {
        out.push('\n');
        write_place(out, finding, root, style)?;
    }
    out.push('\n');
    Ok(())
}

/// The file and line, then the code with the lines found marked.
fn write_place(out: &mut String, finding: &Finding, root: &Path, style: &Style) -> Result<()> {
    let text = std::fs::read_to_string(root.join(&finding.file))?;
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = (finding.range.start.line, finding.range.end.line);
    let place = style.paint("36", &format!("{}:{start}", finding.file));
    // How sure the model is that the rule is broken, then that it is broken
    // on this line rather than another.
    let percent = |p: f64| format!("{:.0}%", p * 100.0);
    let sure = match finding.range_score {
        Some(line) => format!(
            "[problem {} · this line {}]",
            percent(finding.score),
            percent(line)
        ),
        None => format!("[problem {}]", percent(finding.score)),
    };
    let sure = style.dim(&sure);
    let _ = writeln!(out, "  {place}  {sure}");

    // A short span gets a line of context on each side; a long one, such as
    // a whole function, shows only its first lines.
    const LONG: usize = 5;
    const SHOWN: usize = 3;
    let long = end - start + 1 > LONG;
    let (first, last) = if long {
        (start, start + SHOWN - 1)
    } else {
        (start.saturating_sub(1).max(1), (end + 1).min(lines.len()))
    };
    let digits = last.to_string().len();
    for number in first..=last {
        let Some(line) = lines.get(number - 1) else {
            break;
        };
        let marked = (start..=end).contains(&number);
        let marker = if marked {
            style.paint("1;31", "▶")
        } else {
            " ".into()
        };
        let code = clip(&line.replace('\t', "    "));
        let code = if marked { code } else { style.dim(&code) };
        let _ = writeln!(
            out,
            "  {marker} {} {code}",
            style.dim(&format!("{number:>digits$} │"))
        );
    }
    if long {
        let more = end - last;
        let _ = writeln!(
            out,
            "    {} {}",
            " ".repeat(digits),
            style.dim(&format!("… {more} more lines"))
        );
    }
    if !finding.also.is_empty() {
        let mut also: Vec<(usize, f64)> = finding
            .also
            .iter()
            .map(|(range, p)| (range.start.line, *p))
            .collect();
        also.sort_by_key(|(line, _)| *line);
        also.dedup_by_key(|(line, _)| *line);
        let places: Vec<String> = also
            .iter()
            .map(|(line, p)| format!("{line} ({})", percent(*p)))
            .collect();
        let word = if places.len() == 1 { "line" } else { "lines" };
        let also = format!("Also at {word} {}", places.join(", "));
        let _ = writeln!(out, "  {}", style.dim(&also));
    }
    Ok(())
}

fn clip(line: &str) -> String {
    const MAX: usize = WIDTH + 20;
    match line.char_indices().nth(MAX) {
        Some((index, _)) => format!("{}…", &line[..index]),
        None => line.to_string(),
    }
}

/// Colors in a terminal, and in CI logs, which show colors but are not
/// terminals. Never with NO_COLOR.
struct Style {
    color: bool,
}

impl Style {
    fn detect() -> Self {
        Self::new(std::io::stdout().is_terminal())
    }

    fn new(terminal: bool) -> Self {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Self {
            color: !set("NO_COLOR") && (terminal || set("CI")),
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }
}

fn summary_lines(
    findings: &[Finding],
    report: &Report,
    candidates: &[Candidate],
    summary: &Summary,
) -> String {
    let plural = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    let count = |outcome| findings.iter().filter(|f| f.outcome == outcome).count();
    let mut out = format!(
        "Found {}, {} and {} to review.\n",
        plural(count(Outcome::Warning), "warning"),
        plural(count(Outcome::Error), "error"),
        count(Outcome::Review),
    );
    // Code nobody judged must not look like code that passed.
    let not_judged = |kind: fn(&NotJudged) -> bool| {
        report
            .verdicts
            .iter()
            .filter(|verdict| verdict.as_ref().is_err_and(kind))
            .count()
    };
    for (count, why) in [
        (
            not_judged(|why| matches!(why, NotJudged::Failed(_))),
            "the model call failed",
        ),
        (
            not_judged(|why| *why == NotJudged::OverBudget),
            "over maxCostUsd",
        ),
        (
            not_judged(|why| *why == NotJudged::TooLarge),
            "too large for one request; `longContext: true` raises the limit",
        ),
        (
            not_judged(|why| *why == NotJudged::NotCached),
            "not in the cache",
        ),
    ] {
        if count > 0 {
            let _ = writeln!(out, "Not judged: {} ({why}).", plural(count, "candidate"));
        }
    }
    let mut too_large: Vec<&str> = candidates
        .iter()
        .zip(&report.verdicts)
        .filter(|(_, verdict)| **verdict == Err(NotJudged::TooLarge))
        .map(|(candidate, _)| candidate.file.as_str())
        .collect();
    too_large.dedup();
    if !too_large.is_empty() {
        let _ = writeln!(out, "Too large: {}.", too_large.join(", "));
    }
    out.push_str(&not_asked(summary));
    let _ = writeln!(
        out,
        "Finished in {:.1}s on {} with {} · {} judged ({} cached) · {} · {}",
        summary.elapsed.as_secs_f64(),
        plural(summary.files, "file"),
        plural(summary.rules, "rule"),
        plural(report.verdicts.iter().flatten().count(), "candidate"),
        report
            .verdicts
            .iter()
            .flatten()
            .filter(|verdict| verdict.cached)
            .count(),
        summary.model,
        cost(report),
    );
    out
}

/// Files no question was asked about, so that a clean run is not mistaken
/// for a run that looked at everything.
fn not_asked(summary: &Summary) -> String {
    let mut out = String::new();
    if summary.skipped.is_empty() {
        return out;
    }
    let count = |reason| {
        summary
            .skipped
            .iter()
            .filter(|(_, why)| *why == reason)
            .count()
    };
    let plural = |count: usize| if count == 1 { "file" } else { "files" };
    let mut parts = Vec::new();
    let no_rule = count(Skipped::NoRule);
    if no_rule > 0 {
        let mut kinds: Vec<String> = summary
            .skipped
            .iter()
            .filter(|(_, why)| *why == Skipped::NoRule)
            .map(|(file, _)| match file.rsplit_once('.') {
                Some((name, extension)) if !name.ends_with('/') && !name.is_empty() => {
                    format!(".{extension}")
                }
                _ => file.rsplit('/').next().unwrap_or(file).to_string(),
            })
            .collect();
        kinds.sort();
        kinds.dedup();
        let shown = kinds.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        let more = if kinds.len() > 5 { ", …" } else { "" };
        parts.push(format!(
            "{no_rule} {} no rule applies to ({shown}{more})",
            plural(no_rule)
        ));
    }
    for (reason, words) in [
        (Skipped::NotText, "that are not text"),
        (Skipped::Excluded, "in privacy.exclude"),
    ] {
        let n = count(reason);
        if n > 0 {
            let words = if n == 1 {
                words.replace("are", "is")
            } else {
                words.to_string()
            };
            parts.push(format!("{n} {} {words}", plural(n)));
        }
    }
    let _ = writeln!(out, "Not asked about: {}.", parts.join(" · "));
    if summary.coverage {
        for (file, why) in summary.skipped {
            let why = match why {
                Skipped::NoRule => "no rule applies",
                Skipped::NotText => "not text",
                Skipped::Excluded => "privacy.exclude",
            };
            let _ = writeln!(out, "  {file}: {why}");
        }
    } else {
        let _ = writeln!(out, "Run with --coverage to list them.");
    }
    out
}

/// What the run cost: billed input tokens, at the provider's published price.
/// Cached answers are free.
pub fn cost(report: &Report) -> String {
    let digits = report.input_tokens.to_string();
    let mut tokens = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            tokens.push(',');
        }
        tokens.push(digit);
    }
    format!("{tokens} tokens · ${:.4}", report.cost_usd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_shows_tokens_and_dollars() {
        let report = Report {
            input_tokens: 1_234_567,
            cost_usd: 1_234_567.0 * 0.042 / 1e6,
            ..Report::default()
        };
        assert_eq!(cost(&report), "1,234,567 tokens · $0.0519");
        assert_eq!(cost(&Report::default()), "0 tokens · $0.0000");
    }
}
