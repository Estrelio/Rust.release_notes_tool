use std::path::Path;
use std::process::Command;

use thiserror::Error;

const FIELD_SEPARATOR: char = '\u{1f}';
const RECORD_SEPARATOR: char = '\u{1e}';

/// One commit of the release, newest first, as `git log` lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub short_hash: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Error)]
pub enum GitLogError {
    #[error("could not start git")]
    Spawn(#[source] std::io::Error),

    #[error("git log {range} exited with {status}: {stderr}")]
    Failed {
        range: String,
        status: std::process::ExitStatus,
        stderr: String,
    },

    #[error("git log {range} printed output that is not UTF-8")]
    NotUtf8 {
        range: String,
        #[source]
        source: std::string::FromUtf8Error,
    },
}

/// Reads the commits in `from..to`, with their subjects and bodies.
pub fn read_commits(repository: &Path, from: &str, to: &str) -> Result<Vec<Commit>, GitLogError> {
    let range = format!("{from}..{to}");
    let output = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(["log", "--format=%h%x1f%s%x1f%b%x1e", &range])
        .output()
        .map_err(GitLogError::Spawn)?;

    if !output.status.success() {
        return Err(GitLogError::Failed {
            range,
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    let stdout = String::from_utf8(output.stdout).map_err(|source| GitLogError::NotUtf8 {
        range: range.clone(),
        source,
    })?;

    Ok(parse_commits(&stdout))
}

fn parse_commits(log: &str) -> Vec<Commit> {
    log.split(RECORD_SEPARATOR)
        .map(str::trim)
        .filter(|record| !record.is_empty())
        .map(parse_commit)
        .collect()
}

fn parse_commit(record: &str) -> Commit {
    let mut fields = record.splitn(3, FIELD_SEPARATOR);
    Commit {
        short_hash: fields.next().unwrap_or_default().to_owned(),
        subject: fields.next().unwrap_or_default().to_owned(),
        body: fields.next().unwrap_or_default().trim().to_owned(),
    }
}

/// The notes written when Claude does not write them: one `• <subject>` line per commit, the same
/// text as `git log --pretty=format:'• %s' <from>..<to>`.
pub fn render_commit_list(commits: &[Commit]) -> String {
    commits
        .iter()
        .map(|commit| format!("• {}", commit.subject))
        .collect::<Vec<String>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subjects_and_bodies() {
        let log = "abc1234\u{1f}feat: add a\u{1f}Body line one\nBody line two\n\u{1e}\ndef5678\u{1f}fix: b\u{1f}\u{1e}\n";

        let commits = parse_commits(log);

        assert_eq!(
            commits,
            vec![
                Commit {
                    short_hash: "abc1234".to_owned(),
                    subject: "feat: add a".to_owned(),
                    body: "Body line one\nBody line two".to_owned(),
                },
                Commit {
                    short_hash: "def5678".to_owned(),
                    subject: "fix: b".to_owned(),
                    body: String::new(),
                },
            ]
        );
    }

    #[test]
    fn renders_one_bullet_per_subject() {
        let commits = parse_commits("a\u{1f}first\u{1f}\u{1e}b\u{1f}second\u{1f}body\u{1e}");

        assert_eq!(render_commit_list(&commits), "• first\n• second");
    }

    #[test]
    fn parses_an_empty_log() {
        assert!(parse_commits("").is_empty());
    }
}
