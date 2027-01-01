# Editing the desktop translations

## Fix a translation

Find the text in the JSON file for your language. The filenames use language codes. For example, [zh-CN.json](zh-CN.json) is Simplified Chinese and [zh-TW.json](zh-TW.json) is Traditional Chinese.

Each entry pairs the English text on the left with the translation on the right. Here are two entries from [ja.json](ja.json).

```json
{
  "Settings": "設定",
  "{0} · Slot {1}": "{0} · スロット {1}"
}
```

For a wording fix, edit **only the value on the right** in that file. A key can appear on several screens. Check the context and follow the terms already used for that control. If you'd rather report a problem, include the language, screen, current text and suggested wording in an [issue](https://github.com/remesis/UnSynapsed/issues).

- Use natural word order. You can move `{0}` and `{1}`. Keep each placeholder exactly as many times as it appears in English. In the slot example, the app inserts the name at `{0}` and the slot number at `{1}`.
- Preserve the number of `\n` line breaks. Keep units, shortcuts, product names and identifiers recognizable. Be precise about what a button does, especially whether it saves locally, writes to a device or deletes data.
- Keep the file in UTF-8 with sorted, unique keys and two-space indentation. Avoid empty values, extra braces and leading or trailing spaces.

## Add or change English UI text

English comes from the keys shared by every `locales/*.json` file. There is no `en.json`. Reuse a key when the meaning matches. If one word has two meanings, use a more specific phrase. Add new keys with translations to **every** file in the same change. When renaming a key, check for other callers before removing it.

| What you're displaying | How to handle it |
| --- | --- |
| A label or tooltip | Use `tr("Settings")`. Match the English key exactly, including case and punctuation. |
| A phrase with values | Use `trf!("{0} · Slot {1}", name, slot)`. Translate the whole phrase before inserting values so each language can order them. |
| A physical control | Use `input_caption` for input labels. A key marked `Delete` keeps its legend even when the Delete action is translated. |
| A worker message | Keep the diagnostic in English for the CLI and logs. Pass it through `notice` once for display. Test the actual message, including any context and variable fields, in the [message tests](../src/i18n/messages/tests.rs). |

Translate at display time. Keep model names, profile and macro names, paths, hardware IDs and saved keys intact. A profile named `Save` must still be called `Save` in Japanese. Pass user text directly as an argument, even if it contains braces. Keep control logic independent of translated labels.

Use the [existing language helpers](../src/i18n.rs) for casing and grammar. For instance, `uppercase` handles Turkish dotted İ in headings. In Korean, `{0}을(를)` lets the app choose a particle after a Hangul syllable or digit and keep the paired form when pronunciation is unknown.

The app saves the first supported system language on first use, falling back to English. Changing the language updates the UI and the saved preference. The current language is local to the UI thread, so pass the selected `Language` to menus on other threads.

## Check the result

Run `cargo test --locked -p unsynapsed` from the [repository root](../docs/guide.md#building). The [build](../build/locales.rs) checks the dictionaries, placeholders and line breaks, then embeds the translations. Rebuild to see edits. The tests cover language selection, persistence, the menu and bundled fonts.

**If all dictionaries omit a new key, the build can pass and the UI will fall back to English.** Check the changed screen in another language. Include tooltips, empty states, warnings and confirmations. Check for missing glyphs.

Run `cargo test --locked -p unsynapsed dashboard_localizes` for a [screen test](../src/ui/desktop.rs) that needs no device. It renders the dashboard in every language and checks that translated labels and original names appear together. When a test asserts wording you've intentionally changed, update the expected text and keep the assertion.

### Check a layout change

Check the affected view at the [default window size](../CONTRIBUTING.md#open-a-pull-request) and its narrowest supported width. Resize across the point where controls wrap or stack. Repeat at a larger display scale, such as 150%. Try a long translation and a script with tall marks such as Thai. Check labels that change with state, such as **Mute** and **Muted**.

For shared controls or clipping fixes, add or extend a nearby offscreen test.

1. Render the actual control with `ui::offscreen_frame`. Loop over `Language::ALL`. Inside `Language::labels`, call `configure_fonts` before drawing. Include the reported width and scale.
2. Find each expected label in the rendered output. Check `visual_bounding_rect()` against both its control and the shape’s `clip_rect`. A label can fit the panel and still overlap a neighboring button or icon. Check `galley.elided` for unintended truncation. Where shortening is intentional, keep the full value accessible.
3. Switch languages or resize in the same window. Verify that the settings stay unchanged until you edit them. If controls wrap, click one on the next row and check that only its own action runs.

The [mixer test](../src/ui/mixer/console.rs) checks both mute labels and the position of the level reading. Run `cargo test --locked -p unsynapsed translated_mute_buttons_fit`. In [hardware.rs](../src/ui/hardware.rs), use the test filters `numeric_choices_fit_narrow_cards` for display scaling and `wrapped_rate_clicks` for click targets.

## Add a language

1. Add a complete `locales/<code>.json` and register its code, native name and flag in `languages!` in [src/i18n.rs](../src/i18n.rs). The code must match the filename, including case. For example, `pt-BR.json` uses `pt-BR` and the flag `br.png`. Keep existing codes stable because they are saved in preferences.
2. Check `Language::matching` and test regional and script variants, preference order and fallback. Languages sharing a base code may need explicit rules.
3. Add a 64 px PNG in [flags](../assets/languages/flags) with attribution. Update `NAMES` in [subset-fonts.py](../tools/subset-fonts.py) and the [supported languages table](../README.md#supported-languages). Check that the picker displays every native name.

## Fonts and flags

The app includes [Circle Flags](../assets/languages/flags/LICENSE.md) and [renamed Noto Sans subsets](../assets/languages/fonts/OFL.txt) for offline use. Ordinary builds need neither Python nor network access for these assets. Run `cargo test --locked -p unsynapsed bundled_fonts_cover` to check glyphs without system fonts. Only regenerate subsets for missing characters or a new script. For a new script, also check `bundled_fonts` in [style.rs](../src/ui/style.rs) and the [updater size limits](../docs/releasing.md#build-and-inspect).

With Python and `fonttools==4.61.1`, run `python tools/subset-fonts.py --download` from the repository root. This fetches six source fonts from [Google Fonts](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl) and verifies their hashes. For an offline rebuild use `--source DIRECTORY` instead, with those six original TTFs in one folder. Commit only changed subsets.
