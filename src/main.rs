use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use log::LevelFilter;
use reqwest::Url;

use release_notes_tool::claude::ClaudeClient;
use release_notes_tool::cli::{Cli, SubCommands};
use release_notes_tool::credentials::{self, CredentialsLookup};
use release_notes_tool::error_chain::describe_causes;
use release_notes_tool::git_log;
use release_notes_tool::release_notes::{self, NotesSource, ReleaseNotes};

const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    setup_logger(cli.verbose);

    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn setup_logger(verbose: bool) {
    let level = match verbose {
        true => LevelFilter::Debug,
        false => LevelFilter::Info,
    };
    env_logger::builder()
        .filter_level(level)
        .parse_default_env()
        .format(|buffer, record| writeln!(buffer, "{}: {}", record.level(), record.args()))
        .init();
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        SubCommands::Generate {
            from,
            to,
            repository,
            output,
        } => generate(&from, &to, &repository, output.as_deref()).await,
    }
}

async fn generate(
    from: &str,
    to: &str,
    repository: &Path,
    output: Option<&Path>,
) -> anyhow::Result<()> {
    let commits = git_log::read_commits(repository, from, to)?;
    log::info!(
        "Writing release notes for {count} commits in {from}..{to}.",
        count = commits.len()
    );

    // An empty release needs no request, so it does not spend the identity token either.
    let claude = match commits.is_empty() {
        true => None,
        false => create_claude_client().await,
    };
    let notes = release_notes::generate(&commits, claude.as_ref()).await;
    write_notes(&notes, output)?;
    report_source(&notes, output.is_some());
    Ok(())
}

/// Credentials come from the environment only (see `credentials::read_credentials`), so they
/// never appear in a command line.
async fn create_claude_client() -> Option<ClaudeClient> {
    let credentials = match credentials::read_credentials(|name| std::env::var(name).ok()) {
        CredentialsLookup::Found(credentials) => credentials,
        CredentialsLookup::Missing => {
            log::warn!(
                "No Claude API credentials are set (ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN, or \
                 ANTHROPIC_FEDERATION_RULE_ID with ANTHROPIC_ORGANIZATION_ID and \
                 ANTHROPIC_IDENTITY_TOKEN or ANTHROPIC_IDENTITY_TOKEN_FILE), so Claude will not \
                 write the release notes."
            );
            return None;
        }
        CredentialsLookup::IncompleteFederation { missing } => {
            log::warn!(
                "Workload Identity Federation is set up without {missing}, so Claude will not write \
                 the release notes.",
                missing = missing.join(", ")
            );
            return None;
        }
    };

    let base_url_text =
        std::env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_owned());
    let base_url = match Url::parse(&base_url_text) {
        Ok(base_url) => base_url,
        Err(error) => {
            log::warn!(
                "ANTHROPIC_BASE_URL {base_url_text} could not be parsed as a URL ({error}), so Claude \
                 will not write the release notes."
            );
            return None;
        }
    };

    match ClaudeClient::connect(&base_url, credentials, REQUEST_TIMEOUT).await {
        Ok(client) => Some(client),
        Err(error) => {
            log::warn!(
                "{error}{causes}, so Claude will not write the release notes.",
                causes = describe_causes(&error)
            );
            None
        }
    }
}

fn write_notes(notes: &ReleaseNotes, output: Option<&Path>) -> anyhow::Result<()> {
    let path = match output {
        Some(path) => path,
        None => {
            println!("{}", notes.text);
            return Ok(());
        }
    };
    std::fs::write(path, format!("{}\n", notes.text))
        .with_context(|| format!("could not write the release notes to {}", path.display()))
}

/// Says in the log, and on GitHub Actions in the run's annotations, which notes were written.
/// The annotation goes to standard output, so it is printed only when the notes go to a file.
fn report_source(notes: &ReleaseNotes, notes_written_to_file: bool) {
    match notes.source {
        NotesSource::Claude => log::info!("Claude wrote the release notes."),
        NotesSource::CommitList => {
            log::info!("The release notes are the commit list.");
            let on_github_actions =
                std::env::var("GITHUB_ACTIONS").is_ok_and(|value| value == "true");
            if on_github_actions && notes_written_to_file && !notes.text.is_empty() {
                println!(
                    "::warning title=Release notes::Claude did not write the release notes, so they list \
                     the commit subjects. The step log says what failed."
                );
            }
        }
    }
}
