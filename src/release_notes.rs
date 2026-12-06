use crate::claude::ClaudeClient;
use crate::git_log::{self, Commit};

/// Who wrote the notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesSource {
    Claude,
    /// One `• <subject>` line per commit, written when Claude did not write the notes.
    CommitList,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub text: String,
    pub source: NotesSource,
}

/// Writes the notes with Claude when a client is given, and falls back to the commit list when
/// there is no client or the request fails. It never fails: a release must not stop because its
/// notes could not be written by Claude.
pub async fn generate(commits: &[Commit], claude: Option<&ClaudeClient>) -> ReleaseNotes {
    if commits.is_empty() {
        return commit_list(commits);
    }

    let client = match claude {
        Some(client) => client,
        None => return commit_list(commits),
    };

    match client.write_release_notes(commits).await {
        Ok(text) => ReleaseNotes {
            text,
            source: NotesSource::Claude,
        },
        Err(error) => {
            log::warn!(
                "Claude did not write the release notes: {error}{causes}; writing the commit \
                 list instead.",
                causes = describe_causes(&error)
            );
            commit_list(commits)
        }
    }
}

fn commit_list(commits: &[Commit]) -> ReleaseNotes {
    ReleaseNotes {
        text: git_log::render_commit_list(commits),
        source: NotesSource::CommitList,
    }
}

fn describe_causes(error: &dyn std::error::Error) -> String {
    let mut causes = String::new();
    let mut source = error.source();
    while let Some(cause) = source {
        causes.push_str(": ");
        causes.push_str(&cause.to_string());
        source = cause.source();
    }
    causes
}
