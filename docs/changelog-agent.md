# Prepare the in-app changelog

**Settings > General > Updates > Changelog** shows English notes embedded in the executable. The first run records the current version. After an upgrade from a recorded older version, **Show changelog after updates** can open the same notes once the main window is visible. Turning it off leaves the manual viewer available.

Viewing installed notes never queries GitHub, opens a local cache or sends the list of devices. A missing, invalid or mismatched bundle leaves the viewer unavailable. An explicit **Check for updates** can offer a separate **What's New** preview using the GitHub response. That text is unsigned. UnSynapsed ignores links, images and HTML actions in it. **View release on GitHub** builds a project URL from the validated tag and opens it only when clicked.

## Changelog V2.2 presentation

The collapsible **Relevant to your devices** summary is separate from **Full changelog**. It groups matches by feature first, then by the exact set of matching connected model names. Known related capability targets share a heading (for example DPI and sensitivity stages); a PID-only, model-only or mixed-feature entry retains its authored section. Known feature headings follow a stable control-first order (sensitivity, polling, gaming, lighting and other device controls), with unfamiliar headings retaining their first-seen order. Within each feature, exact matching device sets appear once in first-seen order. The previous Ambient and Studio section titles are recognized as exact aliases of their canonical names. Each change is shown once in the summary, even if several devices match. The count is the number of matching changes, not devices.

The release header places the bundled release date next to the version whenever space allows and wraps at smaller widths. An unsigned preview never inherits the installed release date. The full notes always follow the authored section and change order, with green cards for matching devices even when the summary is closed. Consecutive changes with identical matching names share a card. An entry may appear in both reading areas intentionally. Ordinary change types remain in JSON without visible per-entry labels; compatibility and breaking-change notices retain their caution labels.

The bundled schema remains version 1. The app logo and contributor heart are local. Matching, update authority and connectivity are unchanged; no AI service is called at runtime.

## Evidence checklist for changelog authors (including AI-assisted authors)

Before writing or rewriting a release:

- Compare the **previous released tag** with the exact candidate revision (not a working tree or pending PR). Review the actual diff, relevant code paths, and prior notes. Distinguish newly added behavior from regressions, improvements and features already shipped. Verify version and date against release metadata.
- For device claims, inspect the catalog, product IDs, connection routes and applicable capability predicates. Verify the exact model and wired, receiver or Bluetooth route; do not infer support from the model name or a sibling variant. Use narrow PID targets for narrow fixes; avoid widening matches to an entire category. A capability target identifies catalog eligibility, not a guarantee of a live device response.
- Verify native versus software-based or unofficial behavior, experimental/beta status, defaults and app-running requirements from the implementation and user-facing disclosures. Preserve profile/slot, data safety and backend limitations. Do not declare a feature supported or tested merely because an entry compiles.
- Verify Windows, Linux and macOS claims against platform guards, implementation and available CI or test results. Record the actual platform tested; do not assume one platform proves the others.
- Separate automated tests, simulations, compile checks, and physical hardware tests. Only report a hardware pass when recorded evidence identifies the tested model and connection; do not invent test results. Retain unresolved limitations and compatibility warnings.
- Verify credits using actual commit authorship, merged PRs and release acknowledgments; do not infer names or contributions from unrelated PRs. Preserve existing verified contributor credits when rewriting.
- Organize one coherent change per entry. Use one section title per feature family; avoid repeated headings or rephrasing the same change in multiple sections. Merge target lists only when the resulting matching condition is equivalent (especially across OR groups and AND fields); otherwise explain distinct fixes separately, with accurate scope.
- Use clear, concise English. Keep types and validated targets in JSON, not repeated inline tags or device-name prefixes. Author headings around features rather than sets of connected devices. Prefer canonical titles such as Sensitivity & DPI, Polling Rate, Smart Polling, Gaming Mode, Snap Tap, Button Mapping, Calibration, Docks & Receivers, Lighting Studio, Ambient Lighting, Brightness & Dimming and Lighting & Power. Place PID-only notes in the appropriate authored feature section instead of a catch-all hardware section. Do not use prose keyword matching to invent or widen target metadata.
- Run the offline validator. Fix errors, inspect similarity warnings manually and resolve evidence gaps before publishing. Keep a review checklist with the relevant commit, catalog route, test or documentation reference for each substantive claim; if evidence is unavailable, qualify the claim or omit it. The validator does not independently prove release claims or confer update authority.

## For a reviewed release

1. Compare the approved GitHub release body with the release diff, catalog and test evidence. Retain the important changes, limitations, credits and distinction between simulated and hardware results. Leave pending PR features out of historical release notes.
2. Keep GitHub Markdown readable on its own. Use distinct section titles and avoid repeating a change across sections. Write an English summary in `assets/changelog/vVERSION.json` using the [example](changelog-template.json) and [schema](changelog-schema.md). Use short, self-contained entries. Only the interface labels are translated.
3. Choose targets from the [catalog](../devices/catalog.tsv). Check each narrow fix against the exact connection. Test a nearby edition, a different transport and the same model in a second workspace. For an app-wide change, omit `targets`.
4. In [changelog.rs](../src/update/changelog.rs), set `TAG` to the exact release tag and `BUNDLED` to that release’s JSON. Confirm that the version matches the package before building. No separate changelog upload is needed.
5. Validate the document offline and run the focused tests. For the [0.5.0 example](../assets/changelog/v0.5.0.json), use the following commands from the repository root.

```sh
python tools/validate-changelog.py assets/changelog/v0.5.0.json v0.5.0
python -m unittest discover -s tools -p test_validate_changelog.py
cargo test --locked --offline -p unsynapsed update::
cargo test --locked --offline -p unsynapsed ui::updates::
```

Review the narrow-window and translated offscreen tests. If the preview text is malformed or too large, the signed offer must remain usable. Follow the [release checklist](releasing.md) for signing and verification.
