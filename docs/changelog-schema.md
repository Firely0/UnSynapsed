# Application changelog schema 1

The [parser](../src/update/changelog.rs) accepts a UTF-8 JSON document up to 256 KiB. The [offline validator](../tools/validate-changelog.py) checks the same limits and additionally rejects section titles and change text repeated after case and whitespace normalization. Strong word overlap is a review warning only; it does not alter the document. Use named JSON objects, distinct keys and only the fields below. Length limits count UTF-8 bytes. Omit unused fields.

| Object | Required fields | Optional fields |
| --- | --- | --- |
| Document | `schema_version` set to `1`, `version` as a stable semantic version without the tag prefix, `sections` with 1–32 sections | `published_at` as `YYYY-MM-DD` or `null`, `contributors` with up to 32 distinct GitHub usernames without `@` |
| Section | Unique `id`, `title` up to 120 bytes, `icon` and `changes` with 1–64 entries | None |
| Change | `text` up to 2,048 bytes and 24 lines, `type` from the list below | `targets` describing matching connections |

Use at most 256 changes overall. A section ID or icon is a sequence of lowercase ASCII letters and digits separated by single hyphens, up to 80 bytes. The viewer draws `polling`, `download`, `code`, `lighting` and `sparkles` icons and uses a generic symbol for others.

Choose `new-feature`, `improvement`, `bug-fix`, `compatibility`, `breaking-change` or `information` for `type`. Use plain text. Only change text allows line feeds. The viewer also recognizes a two-column archive table. Control characters and bidirectional formatting overrides are rejected. Names, text and contributor handles cannot create clickable destinations.

## Device highlights

Each field in `targets` contains 1–32 distinct strings. An entry matches when **one connected catalog endpoint** matches at least one alternative from each supplied group and the current operating system matches any platform restriction. A platform alone or an empty object leaves an entry without a device highlight. All entries remain in **Full changelog**. The viewer shows an optional summary grouped by feature and then exact matching model set, with known features in a stable order. Entries without a single matching feature use their section heading, with shorter labels for the `ambient` and `lighting-studio` section IDs. The header shows the optional bundled release date beside the version when space allows. The full notes retain matching green highlights even when the summary is closed. Model names are deduplicated by display name. Invalid targets reject the document.

| Field | Supported values |
| --- | --- |
| `categories` | `mice`, `keyboards`, `keypads`, `gamepads`, `headsets`, `mouse-docks`, `mouse-mats`, `rgb-controllers`, `accessories` |
| `capabilities` | `polling-rate`, `high-polling-rate`, `smart-polling`, `dpi`, `sensitivity-stages`, `on-the-fly-sensitivity`, `sensitivity-clutch`, `button-mapping`, `linked-onboard-slots`, `wayland-game-input`, `multimedia-row`, `snap-tap`, `software-snap-tap`, `studio-lighting`, `game-lighting`, `ambient-lighting`, `sleep-lighting`, `rgb-lighting`, `lighting-effects`, `brightness`, `idle-lighting`, `smart-dimming`, `battery`, `oled`, `scroll-wheel`, `smart-reel`, `calibration` |
| `connections` | `wired`, `receiver`, `bluetooth` |
| `platforms` | `windows`, `macos`, `linux` |
| `models` | Full [catalog names](../devices/catalog.tsv), up to 120 bytes each. ASCII case is ignored. |
| `pids` | Four hexadecimal digits for each catalog connection ID. When models are supplied too, the IDs must cover exactly those models. |

Use `linked-onboard-slots` for connections that can list multiple stored profiles, `wayland-game-input` for the Linux USB input routes in the catalog and `multimedia-row` for software function-row shortcuts. Use `idle-lighting` for the display and idle controls shown by the editor.

For changes specific to desktop playback, use `software-snap-tap` to exclude firmware-only routes. Use `studio-lighting`, `game-lighting`, `ambient-lighting` or `sleep-lighting` for those features. A device with a brightness control may lack a compatible live lighting route. These filters check catalog eligibility. Device responses, display sharing and OS power notifications still determine what can run.

The aliases `wireless` and `chroma` mean `receiver` and `rgb-lighting` respectively. Bluetooth has its own group value. A generic `Main` catalog entry can be a radio-only device, so `wired` matches only explicit USB variants and known cable routes. Use `pids` for narrow fixes, especially when the same name spans multiple connections. Highlighting an entry never enables a device command.

See the [example](changelog-template.json), [authoring guide](changelog-agent.md) and [matching predicates](../src/ui/updates.rs).
