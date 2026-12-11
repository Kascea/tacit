use std::fmt::{self, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use clap::ValueEnum;
use miette::{
    Diagnostic, GraphicalReportHandler, GraphicalTheme, LabeledSpan, NamedSource, SourceCode,
};
use tacit_core::candidate::{Position, Range};
use tacit_core::run::{Finding, Outcome, Report};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    /// Code frames for people
    Default,
    /// GitHub Actions annotations
    Github,
    Json,
}

pub struct Summary<'a> {
    pub files: usize,
    pub rules: usize,
    pub model: &'a str,
    pub elapsed: Duration,
}

pub fn render(
    format: Format,
    report: &Report,
    summary: &Summary,
    root: &Path,
    quiet: bool,
) -> Result<String> {
    let shown: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|finding| !quiet || finding.outcome == Outcome::Error)
        .collect();
    Ok(match format {
        Format::Default => {
            let mut out = String::new();
            for finding in shown {
                write_frame(&mut out, finding, root)?;
                out.push('\n');
            }
            out + &summary_lines(report, summary)
        }
        Format::Github => shown.into_iter().map(github_line).collect(),
        Format::Json => {
            let mut value = serde_json::to_value(report)?;
            value["findings"] = serde_json::to_value(shown)?;
            serde_json::to_string_pretty(&value)? + "\n"
        }
    })
}

fn title(finding: &Finding) -> String {
    format!("tacit({})", finding.rule)
}

/// A finding in the shape miette draws.
#[derive(Debug)]
struct Frame<'a> {
    finding: &'a Finding,
    source: Option<(NamedSource<String>, LabeledSpan)>,
}

impl fmt::Display for Frame<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", title(self.finding), self.finding.message)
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
    let mut theme = GraphicalTheme::default();
    theme.characters.advice = "?".into();
    GraphicalReportHandler::new_themed(theme)
        .with_links(false)
        .with_width(100)
        .render_report(out, &Frame { finding, source })?;
    Ok(())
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

fn github_line(finding: &Finding) -> String {
    let level = match finding.outcome {
        Outcome::Error => "error",
        Outcome::Warning => "warning",
        Outcome::Review => "notice",
    };
    // Unescaped file names or messages could inject other workflow commands.
    let data = |text: &str| {
        text.replace('%', "%25")
            .replace('\r', "%0D")
            .replace('\n', "%0A")
    };
    let property = |text: &str| data(text).replace(':', "%3A").replace(',', "%2C");
    format!(
        "::{level} file={},line={},col={},title={}::{} (score {:.2})\n",
        property(&finding.file),
        finding.range.start.line,
        finding.range.start.col,
        property(&title(finding)),
        data(&finding.message),
        finding.score,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_annotations_are_escaped() {
        let at = Position { line: 3, col: 5 };
        let line = github_line(&Finding {
            rule: "r".into(),
            outcome: Outcome::Review,
            message: "50%\n::error::x".into(),
            file: "a,b:c.ts".into(),
            range: Range { start: at, end: at },
            score: 0.7,
            report: 0.85,
            escalate: 0.6,
            model: "m".into(),
        });
        assert_eq!(
            line,
            "::notice file=a%2Cb%3Ac.ts,line=3,col=5,title=tacit(r)::50%25%0A::error::x (score 0.70)\n"
        );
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
