# Contributing to UnSynapsed

You can help by reporting a bug, testing a device, improving the docs, or sending a pull request.

## Report a bug

Search [existing issues](https://github.com/remesis/UnSynapsed/issues) first. Include the app version, operating system, steps to reproduce, and what you expected to happen. For device issues, include the model, firmware version if known, and how it connects.

Remove serial numbers, usernames, and personal paths from screenshots and logs. A short example with made-up inputs is more useful than a private macro library.

## Make a change

Follow the [build instructions](docs/guide.md#building). Keep changes focused, preserve offline use, and add a regression test for any bug you fix.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo check --locked --config profile.dev.package.unsynapsed.debug-assertions=false
```

For a faster edit cycle, name the [crate](docs/guide.md#building) you are changing, for example `cargo test --locked -p unsynapsed-engine`.

The final check exercises the release guard against shipping test-only hardware behavior. Only enable `test-support` under `[dev-dependencies]`. Dependencies do not inherit the caller's `cfg(test)`, so use `unsynapsed_engine::TEST_SUPPORT` for hardware guards (`crate::TEST_SUPPORT` inside the engine).

For hardware support, start with the [catalog audit](docs/catalog-audit.md) and [device implementation guide](docs/adding-a-mouse.md). Test with simulated replies first. Before a live write, back up your settings and check how to restore them. Read the original value, verify the change, restore the original and read it again.

For changes to the optional Windows accessory driver, follow `drivers/windows/README.md` in the source tree. The desktop build and its tests do not require the Windows Driver Kit.

Some devices can only acknowledge receipt. For those commands, document the missing readback and any manual recovery steps. Report the result as acknowledged unless you independently verified the change.

For translation changes, see [Editing the desktop translations](locales/README.md). Include the page name, language and original label when reporting a wording or layout issue.

## Open a pull request

Describe the change, how you tested it, and what remains unverified. Distinguish simulated results from physical device tests. Include a screenshot for visible UI changes.

Keep private captures, vendor software, signing keys, and generated builds out of commits. Contributions use the project's [MIT license](LICENSE).

## Checks and test builds

Draft PRs run the Linux checks. Mark a PR ready for review to run Windows, Linux and macOS. A new push replaces older automatic checks on the same PR. Documentation-only edits get a quick Git diff check.

Maintainers can request a one-off run by adding a label to a PR.

| Label | What runs |
| --- | --- |
| `ci:full` | All three platforms, even on a draft or documentation change |
| `build:all` | The same checks plus downloadable test builds of the PR combined with its base |

Remove and reapply a label to repeat the request. Leaving it on a PR has no effect on later pushes. PR artifacts have a `test-pr-` prefix and may include unreviewed changes. Only run builds from changes you trust.

Each code push to `main` produces one set of `candidates-` artifacts for the final commit. Find them under [Native checks](https://github.com/remesis/UnSynapsed/actions/workflows/ci.yml) for five days. Use **Run workflow** for a fresh build. The `fixed-on-main` label means a fix is available there ahead of a signed release.

Maintainers can find the signing and verification steps in [Preparing a release](docs/releasing.md).
