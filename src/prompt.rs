use std::fmt::Write;

use crate::git_log::Commit;

/// The instructions Claude gets with every request. The readers are the app's developers, who read
/// the notes in Firebase App Distribution and in TestFlight's "What to Test" text, which show plain
/// text only and hold at most 4,000 characters.
pub const SYSTEM_PROMPT: &str = "\
You write the release notes for a test build of a mobile app. The readers are the app's developers.

You get the commits between the previous release and this one, newest first, each with its subject \
and body. Subjects follow Conventional Commits and usually start with the ticket number, such as \
\"(#436) fix(vendor-detail): colour the opening status like the vendor cards\". A merge commit's \
body is the pull request's title, which repeats a commit that is also in the list.

Write the notes as plain text. Firebase App Distribution and TestFlight show the text as it is, so \
use no Markdown: no headings with #, no bold, no backticks, no links.

Group the changes under these headings, in this order, each on its own line, and leave out a \
heading that has no changes:
Features
Fixes
Internal

feat commits go under Features, fix commits under Fixes, and every other type (refactor, chore, \
ci, docs, test, build, perf, style) under Internal. Under each heading, write one line per change, \
starting with \"• \". Say what changed in a short sentence, using only what the commits say; do not \
add reasons or effects that they do not state. End the line with the ticket number in brackets, \
such as (#436), when the commit has one. Describe each change once, even when a commit and its \
merge commit both mention it. Leave out version bump commits and merge commits that add nothing.

Keep the whole text under 2,500 characters. When the changes do not fit, keep every Features and \
Fixes line and shorten Internal into fewer lines.

Reply with the notes only, with nothing before or after them.";

/// The user message: the release's commits, newest first.
pub fn render_commits(commits: &[Commit]) -> String {
    let mut message = String::from("<commits>\n");
    for commit in commits {
        // Writing to a String cannot fail.
        let _ = write!(
            message,
            "<commit hash=\"{hash}\">\n<subject>{subject}</subject>\n<body>{body}</body>\n</commit>\n",
            hash = commit.short_hash,
            subject = commit.subject,
            body = commit.body,
        );
    }
    message.push_str("</commits>");
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_each_commit_with_its_subject_and_body() {
        let commits = vec![Commit {
            short_hash: "abc1234".to_owned(),
            subject: "(#1) feat: add a".to_owned(),
            body: "Why it was added.".to_owned(),
        }];

        assert_eq!(
            render_commits(&commits),
            "<commits>\n<commit hash=\"abc1234\">\n<subject>(#1) feat: add a</subject>\n<body>Why it was added.</body>\n</commit>\n</commits>"
        );
    }
}
