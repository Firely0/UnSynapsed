# Application changelog schema 1

Source of truth: `src/update/changelog.rs` and `src/ui/updates.rs`.

Root: `schema_version` (1), `version` (SemVer without v), optional `published_at` (ISO date recommended), optional `contributors` (username strings), `sections` (1–128). Each section has unique lowercase ASCII slug `id`, nonempty `title`, slug `icon`, and 1–512 `changes`. Each change has nonempty `text`, `type` and optional `targets`. Unknown fields are rejected. Slugs are at most 80 bytes; file limit is 2 MiB.

Types: `new-feature`, `improvement`, `bug-fix`, `compatibility`, `breaking-change`, `information`.

Icons with distinct drawing implementations: `polling`, `download`, `code`, `lighting`, `sparkles`; other slugs currently render the generic circle icon.

Targets are optional arrays of strings. OR within each array, AND between arrays. Empty arrays impose no restriction. A platform-only or untargeted change is not a device-specific change. Model matching uses the current catalog name matcher. Connection predicates describe catalog variants, not necessarily live transport; HyperSpeed currently never matches. Do not use it for targeting until implemented.

| Field | Supported identifiers |
|---|---|
| categories | mice, keyboards, keypads, gamepads, headsets, mouse-docks, mouse-mats, rgb-controllers, accessories |
| capabilities | polling-rate, high-polling-rate, smart-polling, dpi, sensitivity-stages, on-the-fly-sensitivity, sensitivity-clutch, button-mapping, snap-tap, rgb-lighting, chroma, lighting-effects, brightness, idle-lighting, smart-dimming, battery, oled, scroll-wheel, smart-reel, calibration |
| connections | wired, wireless, bluetooth |
| platforms | windows, macos, linux |
| models | verified catalog model names |

The authoring validator is intentionally stricter than the runtime parser about known target identifiers. Neither validator proves hardware support or factual completeness; review the catalog predicates and release evidence. See [template](changelog-template.json).
