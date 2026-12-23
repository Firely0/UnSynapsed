# Editing the desktop translations

Each JSON file maps the same English strings to one language. For a wording fix, edit the value in the relevant file. Keep the keys sorted, use UTF-8 with two-space indentation and preserve line breaks. You can reorder numbered fields such as `{0}` and `{1}` to suit the language. Keep each field the same number of times.

For new UI text, add the English key and its translation to every file. Use `tr("Settings")` for a label and `trf!("Profile {0}", name)` for a complete phrase. Keep product names, user data, paths, IDs and storage keys intact. Translate values at display time so saved profiles and imports keep working across languages. Worker diagnostics stay in English in the CLI and logs. The desktop translates them with `notice`.

Run `cargo test --locked -p unsynapsed`. The build checks the dictionaries and placeholders. The tests check locale selection, persistence, the menu and font coverage. Check the relevant screen for wrapping, especially at narrow widths.

## Fonts and flags

The app includes [Circle Flags](../assets/languages/flags/LICENSE.md) and [renamed Noto Sans subsets](../assets/languages/fonts/OFL.txt) for offline use. Only regenerate the subsets if the font test reports a missing character or you add a script. Ordinary builds need neither Python nor network access for these assets.

With Python and `fonttools==4.61.1`, run `python tools/subset-fonts.py --download` from the repository root. This fetches six source fonts from [Google Fonts](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl) and verifies their hashes. For an offline rebuild use `--source DIRECTORY` instead, with those six original TTFs in one folder. Commit only changed subsets.
