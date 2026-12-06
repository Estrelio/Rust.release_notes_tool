# release_notes_tool

Writes the release notes for a test build from the git commits in a release, with Claude Haiku 5.5.

```sh
ANTHROPIC_API_KEY=... release_notes_tool generate --from v2.0.0+115 --to v2.0.0+116 --output notes.txt
```

The notes are plain text for developers, grouped under Features, Fixes and Internal, with each line's ticket number. Firebase App Distribution and TestFlight show them as they are.

## Credentials

The API key is read from `ANTHROPIC_API_KEY` only, never from an argument, so it does not appear in a command line or a log. Pass it in at run time from 1Password. In GitHub Actions, use `1password/load-secrets-action` with an `op://` reference. Locally, use `op run`:

```sh
ANTHROPIC_API_KEY=op://<vault>/<item>/credential op run -- release_notes_tool generate --from <tag> --to <tag>
```

`ANTHROPIC_BASE_URL` overrides the API address, which the tests use for a mock server.

## When Claude does not write the notes

The command still succeeds, and the notes are one `• <subject>` line per commit, the same as `git log --pretty=format:'• %s' <from>..<to>`. This happens when:

- `ANTHROPIC_API_KEY` is not set;
- the API rejects the request, for example with HTTP 402 when the account has no credit left;
- the request fails after two retries (429, 408 and 5xx responses, connection errors and the 60-second timeout are retried);
- Claude stops for any reason other than `end_turn`, or writes no text.

The log on standard error says what failed. On GitHub Actions, with `--output`, the command also adds a warning annotation to the run.

The command fails only when `git log <from>..<to>` fails or the output file cannot be written.

## Development

```sh
just test
just lint
just check-format
```

The tests use a mock HTTP server and make no calls to the Claude API.

## Release

Push a `v<version>` tag that matches `version` in `Cargo.toml`. The `Build Binaries` workflow builds `release_notes_tool-{linux,macos}-{x86_64,arm64}` and attaches them, with their SHA-256 checksums, to a GitHub release. Projects install a version with Estrelio's `install-rust-tool.sh release_notes_tool <version>`, which downloads the release binary in CI and runs `cargo install` from the tag elsewhere.
