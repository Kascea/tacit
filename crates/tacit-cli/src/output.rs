use std::fmt::{self, Write};
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use miette::{
    Diagnostic, GraphicalReportHandler, GraphicalTheme, LabeledSpan, NamedSource, SourceCode,
};
use tacit_core::candidate::{Position, Range};
use tacit_core::problem::{Problem, Problems};
use tacit_core::run::{Finding, Outcome, Report};

pub struct Summary<'a> {
    pub files: usize,
    pub rules: usize,
    pub model: &'a str,
    pub elapsed: Duration,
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
    source: Option<(NamedSource<String>, LabeledSpan)>,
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
        Some(Box::new(match self.finding.outcome {
            Outcome::Review => format!(
                "score {score:.2}, below report ({report:.2}) but at or above escalate ({escalate:.2}): needs a person to look · {model}"
            ),
            _ => format!("score {score:.2} (reports at ≥ {report:.2}) · {model}"),
        }))
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.source
            .as_ref()
            .map(|(source, _)| source as &dyn SourceCode)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let (_, label) = self.source.as_ref()?;
        Some(Box::new(std::iter::once(label.clone())))
    }
}

fn write_frame(out: &mut String, finding: &Finding, root: &Path) -> Result<()> {
    let text = std::fs::read_to_string(root.join(&finding.file))?;
    let source = byte_span(&text, finding.range).map(|(start, length)| {
        (
            NamedSource::new(&finding.file, text),
            LabeledSpan::new(None, start, length),
        )
    });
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
        (report.over_budget, "over budget"),
        (report.not_cached, "not in the cache"),
    ] {
        if count > 0 {
            let _ = writeln!(out, "Not judged: {} ({why}).", plural(count, "candidate"));
        }
    }
    let _ = writeln!(
        out,
        "Finished in {:.1}s on {} with {} · {} judged ({} cached) · {} · ~${:.4}",
        summary.elapsed.as_secs_f64(),
        plural(summary.files, "file"),
        plural(summary.rules, "rule"),
        plural(report.judged, "candidate"),
        report.cached,
        summary.model,
        report.cost_usd,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_count_characters_not_bytes() {
        let range = Range {
            start: Position { line: 2, col: 3 },
            end: Position { line: 2, col: 5 },
        };
        assert_eq!(byte_span("x\né fn\n", range), Some((5, 2)));
    }
}
