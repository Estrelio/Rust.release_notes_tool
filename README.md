# release_notes_tool

Writes the release notes for a test build from the git commits in a release, with Claude Haiku 5.5.

```sh
ANTHROPIC_API_KEY=... release_notes_tool generate --from v2.0.0+115 --to v2.0.0+116 --output notes.txt
```

The notes are plain text for developers, grouped under Features, Fixes and Internal, with each line's ticket number. Firebase App Distribution and TestFlight show them as they are.

## Credentials

Credentials come from the environment only, never from an argument, so they do not appear in a command line or a log. The first one set wins, in the same order as Anthropic's SDKs:

1. `ANTHROPIC_API_KEY`, sent as `x-api-key`. Handy for testing: pass it in from 1Password with `op run`.
2. `ANTHROPIC_AUTH_TOKEN`, sent as a bearer token. To test without an API key, sign in with `ant auth login` and pass `ANTHROPIC_AUTH_TOKEN="$(ant auth print-credentials --access-token)"`.
3. Workload Identity Federation, for CI. Set `ANTHROPIC_FEDERATION_RULE_ID` (`fdrl_...`), `ANTHROPIC_ORGANIZATION_ID` and either `ANTHROPIC_IDENTITY_TOKEN` or `ANTHROPIC_IDENTITY_TOKEN_FILE`, plus `ANTHROPIC_WORKSPACE_ID` when the rule covers more than one workspace and, optionally, `ANTHROPIC_SERVICE_ACCOUNT_ID`. The tool exchanges the identity token once at `POST /v1/oauth/token` (`jwt-bearer` grant) and sends the access token it gets as a bearer token. The exchange is not retried, because an identity token with a `jti` claim can be exchanged only once.

In GitHub Actions, give the job `permissions: id-token: write` and request the identity token with the audience `https://api.anthropic.com`:

```sh
curl -sSf -G -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
  --data-urlencode "audience=https://api.anthropic.com" "$ACTIONS_ID_TOKEN_REQUEST_URL" | jq -r .value
```

The federation issuer, rule and service account are set up once in the Claude Console under API keys > Connect > CI pipeline.

`ANTHROPIC_BASE_URL` overrides the API address, which the tests use for a mock server.

## When Claude does not write the notes

The command still succeeds, and the notes are one `• <subject>` line per commit, the same as `git log --pretty=format:'• %s' <from>..<to>`. This happens when:

- no credentials are set, or the Workload Identity Federation variables are incomplete;
- the identity token cannot be read or its exchange is rejected;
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
