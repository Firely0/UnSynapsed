# Release notes

[Release checklist](releasing.md) · [Bundled example](../assets/changelog/v0.3.0.json)

Keep the GitHub release body readable as ordinary Markdown. Summarize verified changes, hardware and platform limits, validation and credits. During a manual update check the app can display this body as inert text in **What's New**, separately from installation controls. A large or malformed body can be omitted. The link uses the project's exact GitHub release tag.

For the installed version, **Settings → Updates → Changelog** reads an English JSON document embedded in the executable. The same local document can appear once after an upgrade. The viewer makes no requests, fetches no images and sends no device information. Interface labels are localized separately.

## Prepare an approved release

1. Compare the reviewed notes with the code, catalog and test evidence. Keep limitations and credits. Add `assets/changelog/vVERSION.json` for the matching stable package version. Use the bundled example for structure. Leave prior releases alone.
2. In [changelog.rs](../src/update/changelog.rs), set `TAG` to the exact release tag and `BUNDLED` to the new file. Check the version, publication date, contributor handles and target names.
3. Run `python tools/validate-changelog.py assets/changelog/vVERSION.json vVERSION` with Python 3.11 or newer. Run `cargo test --locked -p unsynapsed -- update:: ui::updates::` and inspect the changelog in the app. Keep release signing and verification unchanged. No separate changelog asset is needed on GitHub.

## Schema 1

Use UTF-8 and at most 256 KiB. Omit unknown fields. Length limits for strings count UTF-8 bytes.

- **Document** requires `schema_version` 1, `version` without the tag prefix, and 1–32 `sections`. Optional `published_at` is a calendar date in `YYYY-MM-DD` format. Optional `contributors` lists up to 32 distinct GitHub usernames without `@`.
- **Section** requires a unique `id`, a `title` of at most 120 bytes, an `icon` and 1–64 `changes`. Use lowercase ASCII letters and numbers separated by single hyphens for IDs and icons, up to 80 bytes. The viewer draws `polling`, `download`, `code`, `lighting` and `sparkles` icons and uses a generic icon for others.
- **Change** requires `text` of at most 2,048 bytes and 24 lines, and a `type` of `new-feature`, `improvement`, `bug-fix`, `compatibility`, `breaking-change` or `information`. Limit the whole document to 256 changes. Prefer plain prose. The viewer supports two-column archive tables. Only the project release and validated contributor profiles have clickable links.
- **Targets** are optional. Each field accepts at most 32 values. Alternatives within one field are combined with OR. All populated fields must match the same connected catalog entry. Platform-only and untargeted changes remain in **Full changelog**. A highlight describes a relevant change and confers no device capability.

| Field | Supported values |
| --- | --- |
| `categories` | `mice`, `keyboards`, `keypads`, `headsets`, `mouse-docks`, `rgb-controllers` |
| `capabilities` | `polling-rate`, `smart-polling`, `button-mapping`, `rgb-lighting`, `lighting-effects`, `oled`, `smart-reel` |
| `connections` | `bluetooth`, `receiver` |
| `platforms` | `windows`, `macos`, `linux` |
| `models` | Full names from [the catalog](../devices/catalog.tsv), case-insensitive, at most 120 bytes each |

Use exact model names when a change concerns one edition or console variant. A catalog connection describes the endpoint and does not prove a paired device is awake.
