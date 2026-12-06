use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug, Clone)]
#[command(author, version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: SubCommands,

    /// Print verbose output.
    #[clap(long, short)]
    pub verbose: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum SubCommands {
    /// Write release notes for the commits in `<from>..<to>`.
    ///
    /// Claude writes them when Claude API credentials are set (an API key, an OAuth token, or
    /// Workload Identity Federation; see the README) and the request succeeds. Otherwise the notes
    /// are one `• <subject>` line per commit, and the command still succeeds.
    Generate {
        /// The revision the release starts after, usually the previous release tag.
        #[clap(long)]
        from: String,

        /// The last revision in the release, usually the current release tag.
        #[clap(long)]
        to: String,

        /// The git repository to read. Defaults to the current directory.
        #[clap(long, short = 'C', default_value = ".")]
        repository: PathBuf,

        /// Where to write the notes. Defaults to standard output.
        #[clap(long, short)]
        output: Option<PathBuf>,
    },
}
