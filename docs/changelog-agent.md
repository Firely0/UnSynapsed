# Prepare the in-app changelog

**Settings > About > Updates > Changelog** shows English notes embedded in the executable. The first run records the current version. After an upgrade from a recorded older version, **Show changelog after updates** can open the same notes once the main window is visible. Turning it off leaves the manual viewer available.

Viewing installed notes never queries GitHub, opens a local cache or sends the list of devices. A missing, invalid or mismatched bundle leaves the viewer unavailable. An explicit **Check for updates** can offer a separate **What's New** preview using the GitHub response. That text is unsigned. UnSynapsed ignores links, images and HTML actions in it. **View release on GitHub** builds a project URL from the validated tag and opens it only when clicked.

## Device highlights

**Relevant to your devices** groups each match by feature, then by the set of connected device names. **Full changelog** keeps every entry in authored order and highlights matches even when the summary is collapsed. Section IDs `ambient` and `lighting-studio` supply the summary headings for those topics when a change has no single feature. Keep targets accurate. A title or matching product name in prose cannot create a match.

## For a reviewed release

1. Compare the approved GitHub release body with the release diff, catalog and test evidence. Retain the important changes, limitations, credits and distinction between simulated and hardware results. Verify contributor names against merged PRs and commit credits. Describe platform limits, default settings and which features need the app running. Keep published notes intact and leave pending PRs out.
2. Keep GitHub Markdown readable on its own. Use distinct section titles and avoid repeating a change across sections. Write an English summary in `assets/changelog/vVERSION.json` using the [example](changelog-template.json) and [schema](changelog-schema.md). Use short, self-contained entries. Only the interface labels are translated.
3. Choose targets from the [catalog](../devices/catalog.tsv). Check each narrow fix against the exact connection. Test a nearby edition, a different transport and the same model in a second workspace. For an app-wide change, omit `targets`.
4. In [changelog.rs](../src/update/changelog.rs), set `TAG` to the exact release tag and `BUNDLED` to that release’s JSON. Confirm that the version matches the package before building. No separate changelog upload is needed.
5. Validate the document offline and run the focused tests. For the [0.6.0 example](../assets/changelog/v0.6.0.json), use the following commands from the repository root.

```sh
python tools/validate-changelog.py assets/changelog/v0.6.0.json v0.6.0
python -m unittest discover -s tools -p test_validate_changelog.py
cargo test --locked --offline -p unsynapsed update::
cargo test --locked --offline -p unsynapsed ui::updates::
```

Resolve duplicate text and inspect similarity warnings. Review the narrow-window and translated offscreen tests. If the preview text is malformed or too large, the signed offer must remain usable. Follow the [release checklist](releasing.md) for signing and verification.
