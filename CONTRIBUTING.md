# Contributing to UnSynapsed

You can help by reporting a bug, [improving a translation](#improve-a-translation), testing a device, editing the docs or sending a pull request.

## Report a bug

Search [existing issues](https://github.com/remesis/UnSynapsed/issues) first. Include the app version or commit, operating system and steps to reproduce. Say what happened and what you expected.

For device issues, include the model, firmware version if known and connection type. If you use a dock or receiver, identify it too. [`--inventory`](docs/guide.md#diagnostics) lists connection IDs.

Remove serial numbers, usernames, and personal paths from screenshots and logs. A short example with made-up inputs is more useful than a private macro library.

## Improve a translation

You can suggest a correction in an issue without building the app. Include the language, screen, current wording and suggested text. For clipped text, include a cropped screenshot and display scale.

For a wording fix, change just the value on the right in [your language's JSON file](locales/). For example, `"Settings": "設定"` maps the English label to Japanese. Keep numbered fields like `{0}` and line breaks intact. Run `cargo test --locked -p unsynapsed` from the repository root.

Adding or changing English UI text? Update every language in the same pull request. The [translation guide](locales/README.md) covers dynamic messages, names that stay unchanged, layout checks and adding a language.

## Change the code

Follow the [build instructions](docs/guide.md#building). Keep changes focused, preserve offline use, and add a regression test for any bug you fix.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo check --locked --config profile.dev.package.unsynapsed.debug-assertions=false
```

For a faster edit cycle, name the [crate](docs/guide.md#building) you are changing, for example `cargo test --locked -p unsynapsed-engine`.

The final check exercises the release guard against shipping test-only hardware behavior. Only enable `test-support` under `[dev-dependencies]`. Dependencies do not inherit the caller's `cfg(test)`, so use `unsynapsed_engine::TEST_SUPPORT` for hardware guards (`crate::TEST_SUPPORT` inside the engine).

For changes to the optional Windows accessory driver, follow the [driver guide](drivers/windows/README.md). The desktop build and its tests do not require the Windows Driver Kit.

For [macro imports](docs/guide.md#supported-macro-sources), use a small synthetic example. Check the actions, timing, loops and repeat imports. Keep imported commands inert. The import preview must leave the library and hardware unchanged.

### Architecture and shared UI

Keep the existing workspace boundaries: the root app owns the egui UI; `import`, `runtime` and `wifi` remain independent and share `engine` and `base`. Keep blocking device I/O off the UI thread and use the existing worker path. Reuse shared implementations rather than duplicating them across devices or platforms.

Reuse shared cards, layouts and controls. Determine feature availability from verified capabilities and the active connection, not from arbitrary model or PID exceptions. Apply shared fixes to all eligible devices. Keep native and software backends independent; a shared UI does not establish hardware support. Hide unsupported controls and preserve unrelated settings, loading and error states.

### Cross-platform features

Prefer cross-platform features whenever practical. Share device capabilities, profile handling, safety checks and UI, and isolate operating system-specific APIs behind small backends. Avoid limiting a feature to one operating system when equivalent functionality is available on others.

Expose only supported capabilities. Platform-specific features remain appropriate when system limitations require them. Mark experimental platform support separately from stable implementations, and report which platforms have been tested.

### Feature labels and experimental features

When adding or changing a feature, review its origin, implementation, platform requirements and maturity. Use the shared `FeatureDisclosure` UI rather than custom badges. Apply only relevant labels: `Unofficial` for functionality not officially offered by the manufacturer, `Native` for hardware/firmware-backed functionality, `Software-based` for application-managed functionality, and `BETA` for experimental or insufficiently validated functionality. Qualify the platform only when useful and accurate. Stable ordinary features do not need unnecessary labels.

Keep device pages and Welcome's experimental feature inventory consistent with verified capabilities and platform support. Avoid repeating a backend label already shown by the parent card, but retain applicable feature-specific labels. Welcome entries should be self-contained. Discovery must not enable experimental features automatically. Localize new text, test disclosure and availability cases, and explain the selected labels (or why none are needed) in the PR. See [feature disclosure guidance](AGENTS.md#feature-disclosures-and-welcome).

### Profile and hardware safety

Keep editor drafts, saved profiles, temporary live overrides and onboard slots separate. Previews and refreshes must not modify hardware. Preserve confirmation for full writes and new onboard macro uploads, respect lighting opt-outs, and preserve existing storage keys or provide a tested migration.

Verify the physical unit, connection, interface, receiver child and relevant profile or slot before writing. A PID alone does not identify a physical unit. Require evidence of support for each connection; reject ambiguous targets and discard stale replies after reconnects or profile changes. Restore only confirmed settings within their original scope. Validate protocol replies and firmware limits, preserve unrelated register bits, and represent failed reads as unknown rather than writing fallback values.

### Local API compatibility

When adding or changing device capabilities, review the [local API contract](docs/local-api.md). Include useful, verified, non-sensitive state and tests, or explain why API exposure is inappropriate. Reuse existing scoped caches and worker replies; do not add API-specific hardware polling or expose editor drafts as live state.

Preserve the opt-in, authenticated, loopback-only, read-only API and v1 compatibility. Keep unknown values null, document units and freshness, and synchronize capabilities, documentation and the [OpenAPI schema](docs/local-api.openapi.json) with actual routes. Never expose credentials or personal data. Any future write API requires separate explicit permissions and the normal worker safety path.

### Test a device change

Start with the [catalog audit](docs/catalog-audit.md) and [device implementation guide](docs/adding-a-mouse.md). Test with simulated replies first. If a model has a [device file](docs/device-files.md), keep that test fixture in sync with the catalog.

Automated tests must not open physical devices or modify a user’s library. Cover affected models and transports, representative native, software-only and unsupported cases, malformed replies, lost acknowledgments and stale state. Assert zero hardware writes when safety checks reject an operation. Use offscreen tests for shared UI changes.

Before a live write, obtain the device owner’s approval, back up the original settings and agree on a recovery plan. Test one reversible setting at a time. Read the original value, verify the change, restore the original and read it again. Report reads and writes separately for each connection. If the device only acknowledges receipt, say so and document any manual recovery steps. After a timeout, read back before retrying; never blindly resend a write or overwrite an external change during rollback. Stop if identity or restoration is uncertain.

## Open a pull request

Describe the change, how you tested it, and what remains unverified. Distinguish simulated results from physical device tests. Include a screenshot for visible UI changes.

Keep private captures, vendor software, signing keys, and generated builds out of commits. Contributions use the project's [MIT license](LICENSE).

## Checks and test builds

For documentation alone, run `git diff --check`. [Native checks](.github/workflows/ci.yml) use a quick diff check for recognized docs, including `locales/README.md`. Translation JSON, bundled assets and the embedded flag license are part of the app and run the code checks.

Draft code PRs run the Linux checks. Mark a PR ready for review to run Windows, Linux and macOS. A new push replaces older automatic checks on the same PR.

Maintainers can request a one-off run by adding a label to a PR.

| Label | What runs |
| --- | --- |
| `ci:full` | All three platforms, even on a draft or documentation change |
| `build:all` | The same checks plus downloadable test builds of the PR combined with its base |

Remove and reapply a label to repeat the request. Leaving it on a PR has no effect on later pushes. PR artifacts have a `test-pr-` prefix and may include unreviewed changes. Only run builds from changes you trust.

Each code push to `main` produces one set of `candidates-` artifacts for the final commit. Find them under [Native checks](https://github.com/remesis/UnSynapsed/actions/workflows/ci.yml) for five days. Use **Run workflow** for a fresh build. The `fixed-on-main` label means a fix is available there ahead of a signed release.

Maintainers can find the signing and verification steps in [Preparing a release](docs/releasing.md).

## Release-note tags

Optional leading tags on release-note bullets allow the application to highlight changes relevant to connected devices. Use lowercase kebab-case, for example `- [keyboards][high-polling-rate][bug-fix] Improved polling stability.` Categories, capabilities, connections and platforms are ANDed across groups and ORed within each group. Descriptive tags do not restrict matching. Use `[overall]` for general changes. Do not infer support from a tag: use existing catalog capabilities and connected endpoints. Unsupported or unknown tags must never hide release text. Do not send connected device information to release servers. Keep old untagged notes compatible with model-name matching. Update the shared tag parser when adding a new supported targeting tag. Connection types without reliable evidence must not produce a positive match.


## Release notes authoring

Follow [the changelog authoring guide](docs/changelog-agent.md) when preparing or revising release notes. Generate separate application JSON from verified changes; do not invent device support or test results. GitHub Markdown requires no targeting tags.

Use the [JSON schema](docs/changelog-schema.md) and [JSON template](docs/changelog-template.json) for application notes.
