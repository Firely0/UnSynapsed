# Application changelog authoring agent

GitHub release notes are the human-facing source, in ordinary Markdown. Do not add targeting tags to them or rewrite a published release. Generate a separate English JSON document for UnSynapsed from the reviewed release notes and verified changes. Do not publish automatically.

1. Read the release notes, actual diff, catalog and test evidence. Preserve every substantive change, limitation, credit and link; never invent support or test results. Ask about uncertain scope.
2. Group changes into meaningful sections, with stable unique IDs and an icon supported by the UI. Use concise, self-contained changes. Preserve HTTPS Markdown links in change text.
3. Assign a change type and only verified targets. Consult [schema](changelog-schema.md) and `structured_matches` / `tag_matches` in `src/ui/updates.rs`. General changes use `{}`. Prefer exact catalog model names for narrow fixes. Do not use descriptive tags as capabilities.
4. Use [JSON template](changelog-template.json), replace all example content and save as `assets/changelog/vVERSION.json`. Preserve verified contributor usernames without @. Compare against the source release notes for omissions and duplicate claims.
5. Validate using `python tools/validate-changelog.py assets/changelog/vVERSION.json VERSION` and run the Rust tests. Stage the reviewed JSON as `UnSynapsed-changelog.json` for the matching release. Do not modify signed update artifacts or historical GitHub releases.

The application renders JSON as categories and device-specific groups; targeting metadata is not prose. Keep the original release language at display time and localize application controls separately. If JSON is unavailable, the app can fall back to Markdown.
