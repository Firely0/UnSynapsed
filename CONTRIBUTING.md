# Contributing to UnSynapsed

You can help by reporting a bug, [improving a translation](#improve-a-translation), testing a device, editing the docs or sending a pull request.

## Report a bug

Search [existing issues](https://github.com/remesis/UnSynapsed/issues) first. Include the app version or commit, operating system and steps to reproduce. Say what happened and what you expected.

For device issues, include the model, firmware version if known and connection type. If you use a dock or receiver, identify it too. [`--inventory`](docs/guide.md#diagnostics) lists connection IDs.

Remove serial numbers, usernames, and personal paths from screenshots and logs. A short example with made-up inputs is more useful than a private macro library.

## Improve a translation

You can suggest a correction in an issue without building the app. Include the language, screen, current wording and suggested text. For clipped text, include the window size and display scale. A screenshot of the whole app window helps us reproduce it.

For a wording fix, change just the value on the right in [your language's JSON file](locales/). For example, `"Settings": "設定"` maps the English label to Japanese. Keep numbered fields like `{0}` and line breaks intact. Run `cargo test --locked -p unsynapsed` from the repository root.

Adding or changing English UI text? Update every language in the same pull request. The [translation guide](locales/README.md) covers dynamic messages, names that stay unchanged, layout checks and adding a language.

## Change the code

Follow the [build instructions](docs/guide.md#building). Keep changes focused and preserve offline use. For a bug fix, add a regression test where feasible. If the failure depends on a setup you can’t reproduce, test the parts you can simulate and describe what still needs checking.

While editing, test just the affected [crate](docs/guide.md#building), for example `cargo test --locked -p unsynapsed-engine`. Before submitting code, run the workspace checks.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo check --locked --config profile.dev.package.unsynapsed.debug-assertions=false
```

Before removing a workaround, check why it was added. Cover the original case and the new one. Keep code moves separate from behavior changes so reviewers can compare them easily.

Keep synthetic device and profile data in a temporary directory. Test library overrides apply to the current thread. Pass an explicit temporary path to any worker that needs the same files.

The final check exercises the release guard against shipping test-only hardware behavior. Only enable `test-support` under `[dev-dependencies]`. Dependencies do not inherit the caller's `cfg(test)`, so use `unsynapsed_engine::TEST_SUPPORT` for hardware guards (`crate::TEST_SUPPORT` inside the engine).

For changes to the optional Windows accessory driver, follow the [driver guide](drivers/windows/README.md). The desktop build and its tests do not require the Windows Driver Kit.

For [macro imports](docs/guide.md#supported-macro-sources), use a small synthetic example. Check the actions, timing, loops and repeat imports. Keep imported commands inert. The import preview must leave the library and hardware unchanged.

### Shared features

- Check which models and connections share the change. Use simulated replies to cover distinct protocols. Where possible, include a second supported device and a nearby unsupported variant. Reuse the [shared UI labels](AGENTS.md#feature-disclosures-and-welcome) to explain when a feature requires the running app or a particular operating system. Welcome should use the same checks as the device page. Test both the available and unavailable cases.
- Keep previews read-only and temporary overrides separate from saved profiles and device memory. Test a completed edit and a canceled one. Try switching profiles during an edit or reconnecting a device of the same model before a reply.
- Test a blocked request, a refused write and a lost reply separately. A blocked request sends no write. A refusal must leave matching changes from other apps alone. After a timeout, check the actual value before attempting recovery.
- For a remap, say what the button normally sends, which app had focus, whether the original action also ran and what happened on release or a change of focus.
- For [local API](docs/local-api.md) changes, keep the [schema](docs/local-api.openapi.json), documentation and tests in sync. Use existing cached readings, preserve unknown values and keep access optional, authenticated and read-only.

### Test a device change

Start with the [catalog audit](docs/catalog-audit.md) and [device implementation guide](docs/adding-a-mouse.md). Test with simulated replies first. If a model has a [device file](docs/device-files.md), keep that test fixture in sync with the catalog.

Before a live write, back up your settings and check how to restore them. Read the original value, verify the change, restore the original and read it again. Report reads and writes separately for each connection. If the device only acknowledges receipt, say so and document any manual recovery steps.

## Open a pull request

Describe the change, which existing behavior you checked, how you tested it and what remains unverified. Distinguish simulated results from physical device tests.

For visible UI changes, attach **Before** (base branch) and **After** (your change) screenshots to the [PR description](docs/pull_request_template.md). Capture the entire app window, edge to edge. Use the default **1280 × 910** window at 100% display scale when practical.

Keep the view, sample data, language, scroll position, window size and scale the same in both shots. For a [layout fix](locales/README.md#check-a-layout-change), use the settings that reproduce the problem, even if they differ from the defaults. Include the OS, language, window size and scale in the description.

One pair per distinct layout is enough, even when many devices or languages share it. A new screen only needs **After**. If you can’t capture a view, explain why and give steps to reproduce it.

Keep private captures, vendor software, signing keys, and generated builds out of commits. Contributions use the project's [MIT license](LICENSE).

## Checks and test builds

For documentation alone, check links and examples. Run `git diff --check` for unstaged edits and `git diff --cached --check` for staged edits. [Native checks](.github/workflows/ci.yml) use a quick diff check for recognized docs, including `locales/README.md`. Translation JSON, bundled assets and the embedded flag license are part of the app and run the code checks.

The Linux job also checks the manifest and changelog tools with `python3 -IB -m unittest discover -s tools` and the catalog site with `python3 -B -m unittest website.test_build`. Both suites use offline fixtures.

Draft code PRs run the Linux checks. Mark a PR ready for review to run Windows, Linux and macOS. A new push replaces older automatic checks on the same PR.

Maintainers can request a one-off run by adding a label to a PR.

| Label | What runs |
| --- | --- |
| `ci:full` | All three platforms, even on a draft or documentation change |
| `build:all` | The same checks plus downloadable test builds of the PR combined with its base |

Remove and reapply a label to repeat the request. Leaving it on a PR has no effect on later pushes. PR artifacts have a `test-pr-` prefix and may include unreviewed changes. Only run builds from changes you trust.

Each code push to `main` produces one set of `candidates-` artifacts for the final commit. Find them under [Native checks](https://github.com/remesis/UnSynapsed/actions/workflows/ci.yml) for five days. Use **Run workflow** for a fresh build. The `fixed-on-main` label means a fix is available there ahead of a signed release.

Maintainers can find the signing and verification steps in [Preparing a release](docs/releasing.md).

For the in-app release notes, follow the [changelog guide](docs/changelog-agent.md). It includes the offline validator and a sample file.
