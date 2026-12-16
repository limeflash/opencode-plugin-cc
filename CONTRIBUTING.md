# Contributing

Thanks for helping. Issues and pull requests are welcome.

## Layout

| Path | What it is |
|---|---|
| `plugins/opencode/commands/` | slash commands (thin: they call the companion) |
| `plugins/opencode/agents/` | the `opencode-rescue` forwarding subagent |
| `plugins/opencode/skills/` | guidance Claude loads when using the plugin |
| `plugins/opencode/prompts/`, `schemas/` | review prompts and the review-output schema |
| `plugins/opencode/hooks/hooks.json` | SessionStart / SessionEnd / Stop hooks |
| `plugins/opencode/scripts/companion` | POSIX launcher: finds, downloads or builds the binary |
| `plugins/opencode/companion/` | the Rust companion (all the logic) |
| `DESIGN.md` | the specification, including verified opencode behaviour |

## Working on the companion

```bash
cd plugins/opencode/companion
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The crate is its own Cargo workspace, `Cargo.lock` included: Claude Code installs only `plugins/opencode`,
and the launcher's build from source needs the lock file there.

- No `unsafe` (`unsafe_code = "forbid"`), no `unwrap()` outside tests, no new dependency without a reason.
- Every behaviour change comes with a test. Integration tests in `companion/tests/cli.rs` drive the real
  binary against the `fake-opencode` test double (`tests/support/fake_opencode.rs`, a Rust binary, so
  they run on Windows too), selected with `OPENCODE_BIN` and scripted through
  environment variables.
- If you rely on how opencode behaves, verify it against a real opencode and note it in `DESIGN.md`
  with the version you checked.

To try a local build inside Claude Code, point the launcher at it:

```bash
cargo build --release --manifest-path plugins/opencode/companion/Cargo.toml --bin opencode-companion
```

```bash
export OPENCODE_COMPANION_BIN="$PWD/plugins/opencode/companion/target/release/opencode-companion"
```

## Pull requests

- Keep them focused; describe what changed and why, and how you checked it (the template asks).
- Update `CHANGELOG.md` under the unreleased section for anything users will notice.
- Versions in `marketplace.json`, `plugin.json` and `Cargo.toml` must match; CI checks this.

## Releases

Bump the three versions, update the changelog, then push a tag `vX.Y.Z`. The release workflow builds
the companion for every platform and publishes the archives with their SHA-256 sums; the launcher
downloads the one matching the plugin version. To rebuild an existing tag (say a runner was
unavailable), run the Release workflow by hand with that tag: `gh workflow run release.yml -f tag=vX.Y.Z`.
