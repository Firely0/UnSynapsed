# Prepare the in-app changelog

**Settings > UnSynapsed > Updates > Changelog** shows English notes embedded in the executable. The first run records the current version. After an upgrade from a recorded older version, **Show changelog after updates** can open the same notes once the main window is visible. Turning it off leaves the manual viewer available.

Viewing installed notes never queries GitHub, opens a local cache or sends the list of devices. A missing, invalid or mismatched bundle leaves the viewer unavailable. An explicit **Check for updates** can offer a separate **What's New** preview using the GitHub response. That text is unsigned. UnSynapsed ignores links, images and HTML actions in it. **View release on GitHub** builds a project URL from the validated tag and opens it only when clicked.

## For a reviewed release

1. Compare the approved GitHub release body with the release diff, catalog and test evidence. Retain the important changes, limitations, credits and distinction between simulated and hardware results. Leave pending PR features out of historical release notes.
2. Keep GitHub Markdown readable on its own. Write an English summary in `assets/changelog/vVERSION.json` using the [example](changelog-template.json) and [schema](changelog-schema.md). Use short, self-contained entries. Only the interface labels are translated.
3. Choose targets from the [catalog](../devices/catalog.tsv). Check each narrow fix against the exact connection. Test a nearby edition, a different transport and the same model in a second workspace. For an app-wide change, omit `targets`.
4. In [changelog.rs](../src/update/changelog.rs), set `TAG` to the exact release tag and `BUNDLED` to that release’s JSON. Confirm that the version matches the package before building. No separate changelog upload is needed.
5. Validate the document offline and run the focused tests. For the [0.4.0 example](../assets/changelog/v0.4.0.json), use the following commands from the repository root.

```sh
python tools/validate-changelog.py assets/changelog/v0.4.0.json v0.4.0
cargo test --locked --offline -p unsynapsed -- update:: ui::updates::
```

Review the narrow-window and translated offscreen tests. If the preview text is malformed or too large, the signed offer must remain usable. Follow the [release checklist](releasing.md) for signing and verification.
