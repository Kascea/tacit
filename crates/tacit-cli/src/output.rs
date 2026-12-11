use std::fmt::{self, Write};
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use miette::{
    Diagnostic, GraphicalReportHandler, GraphicalTheme, LabeledSpan, NamedSource, SourceCode,
};
use tacit_core::candidate::{Position, Range};
use tacit_core::finder::Skipped;
use tacit_core::problem::{Problem, Problems};
use tacit_core::run::{Finding, Outcome, Report};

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

/// The same output everywhere: in a terminal, in CI and in a file.
pub fn render(report: &Report, summary: &Summary, root: &Path, quiet: bool) -> Result<String> {
    let mut out = String::new();
    for finding in &report.findings {
        if !quiet || finding.outcome == Outcome::Error {
            write_frame(&mut out, finding, root)?;
            out.push('\n');
        }
    }
    Ok(out + &summary_lines(report, summary))
}

/// CI logs show colors but are not terminals, so miette would draw plain text.
fn theme() -> GraphicalTheme {
    themed(std::io::stdout().is_terminal())
}

fn themed(terminal: bool) -> GraphicalTheme {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let color = !set("NO_COLOR") && (terminal || set("CI"));
    let mut theme = if color {
        GraphicalTheme::unicode()
    } else {
        GraphicalTheme::unicode_nocolor()
    };
    theme.characters.advice = "?".into();
    theme
}

/// A finding in the shape miette draws.
#[derive(Debug)]
struct Frame<'a> {
    finding: &'a Finding,
    /// The file, and a label for each line the finding points at.
    source: Option<(NamedSource<String>, Vec<LabeledSpan>)>,
}

impl fmt::Display for Frame<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tacit({}): {}", self.finding.rule, self.finding.message)
    }
}

impl std::error::Error for Frame<'_> {}

impl Diagnostic for Frame<'_> {
    fn severity(&self) -> Option<miette::Severity> {
        Some(match self.finding.outcome {
            Outcome::Error => miette::Severity::Error,
            Outcome::Warning => miette::Severity::Warning,
            Outcome::Review => miette::Severity::Advice,
        })
    }

    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        let Finding {
            score,
            report,
            escalate,
            model,
            ..
        } = self.finding;
        let help = match self.finding.outcome {
            Outcome::Review => format!(
                "score {score:.2}, below report ({report:.2}) but at or above escalate ({escalate:.2}): needs a person to look · {model}"
            ),
            _ => format!("score {score:.2} (reports at ≥ {report:.2}) · {model}"),
        };
        Some(Box::new(match self.finding.located {
            Some(located) => format!("{help} · line chosen with probability {located:.2}"),
            None => help,
        }))
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.source
            .as_ref()
            .map(|(source, _)| source as &dyn SourceCode)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let (_, labels) = self.source.as_ref()?;
        Some(Box::new(labels.iter().cloned()))
    }
}

fn write_frame(out: &mut String, finding: &Finding, root: &Path) -> Result<()> {
    let text = std::fs::read_to_string(root.join(&finding.file))?;
    let ranges = std::iter::once(finding.range).chain(finding.also.iter().copied());
    let labels: Vec<LabeledSpan> = ranges
        .filter_map(|range| byte_span(&text, range))
        .enumerate()
        .map(|(index, (start, length))| match index {
            0 => LabeledSpan::new(None, start, length),
            _ => LabeledSpan::new(Some("also here".into()), start, length),
        })
        .collect();
    let source = (!labels.is_empty()).then(|| (NamedSource::new(&finding.file, text), labels));
    GraphicalReportHandler::new_themed(theme())
        .with_links(false)
        .with_width(100)
        .render_report(out, &Frame { finding, source })?;
    Ok(())
}

/// Mistakes in tacit.yaml files, each drawn at its line. They go to stderr.
pub fn render_problems(problems: &Problems) -> String {
    let handler = GraphicalReportHandler::new_themed(themed(std::io::stderr().is_terminal()))
        .with_links(false)
        .with_width(100);
    let mut out = String::new();
    for problem in &problems.0 {
        let frame = ProblemFrame {
            problem,
            source: NamedSource::new(&problem.file, problem.source.to_string()),
        };
        if handler.render_report(&mut out, &frame).is_err() {
            let _ = writeln!(out, "{}", Problems(vec![problem.clone()]));
        }
    }
    out
}

#[derive(Debug)]
struct ProblemFrame<'a> {
    problem: &'a Problem,
    source: NamedSource<String>,
}

impl fmt::Display for ProblemFrame<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem.title())
    }
}

impl std::error::Error for ProblemFrame<'_> {}

impl Diagnostic for ProblemFrame<'_> {
    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        let help = self.problem.help.as_ref()?;
        Some(Box::new(help))
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        Some(&self.source)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let Problem { start, len, .. } = *self.problem;
        Some(Box::new(std::iter::once(LabeledSpan::new(
            None, start, len,
        ))))
    }
}

fn byte_span(text: &str, range: Range) -> Option<(usize, usize)> {
    let offset = |position: Position| {
        let line_start = match position.line {
            1 => 0,
            line => text.match_indices('\n').nth(line - 2)?.0 + 1,
        };
        let line = text[line_start..].split('\n').next()?;
        let column = line
            .char_indices()
            .nth(position.col - 1)
            .map_or(line.len(), |(index, _)| index);
        Some(line_start + column)
    };
    let start = offset(range.start)?;
    Some((start, offset(range.end)?.checked_sub(start)?))
}

fn summary_lines(report: &Report, summary: &Summary) -> String {
    let plural = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    let mut out = format!(
        "Found {}, {} and {} to review.\n",
        plural(report.count(Outcome::Warning), "warning"),
        plural(report.count(Outcome::Error), "error"),
        report.count(Outcome::Review),
    );
    // Code nobody judged must not look like code that passed.
    for (count, why) in [
        (report.failed, "the model call failed"),
        (report.over_budget, "over maxCostUsd"),
        (
            report.too_large,
            "too large for one request; `longContext: true` raises the limit",
        ),
        (report.not_cached, "not in the cache"),
    ] {
        if count > 0 {
            let _ = writeln!(out, "Not judged: {} ({why}).", plural(count, "candidate"));
        }
    }
    if !report.too_large_files.is_empty() {
        let _ = writeln!(out, "Too large: {}.", report.too_large_files.join(", "));
    }
    out.push_str(&not_asked(summary));
    let _ = writeln!(
        out,
        "Finished in {:.1}s on {} with {} · {} judged ({} cached) · {} · {}",
        summary.elapsed.as_secs_f64(),
        plural(summary.files, "file"),
        plural(summary.rules, "rule"),
        plural(report.judged, "candidate"),
        report.cached,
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

    #[test]
    fn spans_count_characters_not_bytes() {
        let range = Range {
            start: Position { line: 2, col: 3 },
            end: Position { line: 2, col: 5 },
        };
        assert_eq!(byte_span("x\né fn\n", range), Some((5, 2)));
    }
}
