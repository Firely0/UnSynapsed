# Firmware article review

Reviewed on 30 December 2026. The [manual check](guide.md#device-firmware) compares fresh values only when the [manifest parser](../crates/engine/src/catalog/firmware/publication.rs) recognizes the model and guide together and the connection meets the stated requirements. The app builds the article URL locally. It never follows a short link or opens a download from the manifest.

## Unconfirmed model matches

The links in the first column point to Razer product manifests. The table records where the eight distinct `guide` tokens redirected during review. An article number alone does not establish which submodel or component the updater supports. All eleven values remain informational. None of these listings supplied a separate receiver version.

| Base ID | Product | Device version | Token → article | Reason to keep separate |
| --- | --- | --- | --- | --- |
| [00DD](https://apps.razer.com/synapse/products/221/mw/manifest.json) | Boomslang 20th Anniversary Edition | 1.0.0.0 | `dy0u26` → 15091 | Same token as Cobra Pro 00AF |
| [00DE](https://apps.razer.com/synapse/products/222/mw/manifest.json) | Viper V3 Pro SE | 1.0.0.0 | `I5GeXB` → 14169 | Same token as Viper V3 Pro 00C0. The SE has a separate [support page](https://mysupport.razer.com/app/answers/detail/a_id/20579). |
| [00F1](https://apps.razer.com/synapse/products/241/mw/manifest.json) | Mouse Dock V2 Pro | 1.0.6.0 | `XNt1KV` → 6387 | Same token as [Mouse Dock Pro 00A4](https://apps.razer.com/synapse/products/164/mw/manifest.json) |
| [02E1](https://apps.razer.com/synapse/products/737/mw/manifest.json) | Blade 18 | 0.0.1.0 | `c0q4iz` → 19866 | Different Blade 18 base ID 02C7. Exact hardware generation and component unconfirmed. |
| [0532](https://apps.razer.com/synapse/products/1330/mw/manifest.json) | Leviathan V2 | 1.6.1.0 | `imLZBc` → 13176 | Shared across two Leviathan IDs and a Nommo |
| [055A](https://apps.razer.com/synapse/products/1370/mw/manifest.json) | Nommo V2 Pro | 1.6.1.0 | `imLZBc` → 13176 | Same package and guide as 0532 |
| [05A3](https://apps.razer.com/synapse/products/1443/mw/manifest.json) | Leviathan V2 | 0.3.0.0 | `imLZBc` → 13176 | Same guide as 0532 with a different device version |
| [0A5A](https://apps.razer.com/synapse/products/2650/mw/manifest.json) | Wolverine V3 Tournament Edition 8K PC | 1.0.9.0 | `9TVnVI` → 13705 | Same token as Huntsman V3 Pro keyboard 02A6 |
| [1025](https://apps.razer.com/synapse/products/4133/mw/manifest.json) | Raiju V3 Pro | 1.0.0.0 | `oscsn9` → 15029 | Same token as Wolverine V3 Pro 0A4C |
| [1030](https://apps.razer.com/synapse/products/4144/mw/manifest.json) | Raiju V3 Pro Signature Edition | 1.0.0.0 | `oscsn9` → 15029 | Same Wolverine token on another edition |
| [B00A](https://apps.razer.com/synapse/products/45066/mw/manifest.json) | Basilisk V3 Pro 35K Xbox 25th Anniversary Edition | 1.0.3.0 | `k522ox` → 15091 | Same token as 00CC. Requires HyperFlux V2 00CF. |

The three speaker listings specify `versionDevice`. The other eight have only `version`, which the parser uses as the device field in the absence of both component fields. A laptop BIOS, embedded controller or VBIOS version cannot be derived from it.

## Guides by printed model number

The [firmware page](../src/ui/firmware.rs) offers these separately from a live lookup. Confirm the printed model before using a guide. Neither the article nor the updater package supplies a device or receiver version for comparison.

| Base ID | Product | Razer guide |
| --- | --- | --- |
| 0085 | Basilisk V2 | [RZ01-0316](https://mysupport.razer.com/app/answers/detail/a_id/4554) |
| 0091 | Viper 8KHz | [RZ01-03580](https://mysupport.razer.com/app/answers/detail/a_id/4540) |
| 028D | BlackWidow V4 Pro | [RZ03-0468x](https://mysupport.razer.com/app/answers/detail/a_id/13898) |
| 051C | Nari | [RZ04-02680](https://mysupport.razer.com/app/answers/detail/a_id/1640) |

The [Goliathus Chroma guide](https://mysupport.razer.com/app/answers/detail/a_id/1637) specifically names **RZ02-025001**. USB ID 0C01 alone cannot confirm that number. Only the standard Goliathus page offers this link, with the model number in the link text. Extended (0C02) and 3XL (0C06) keep the general support search.

## General support pages

The separate **Razer Support** link opens model pages for DeathAdder V2 (0084, article 3717), DeathAdder V3 Pro (00B6, 20158), Viper V3 Pro SE (00DE, 20579), Seiren V2 X (0543, 5726), Kraken V4 (056B, 14265), Kiyo (0E03, 3558) and Kiyo Pro (0E05, 4104). Other models open a product-name search. A support page never enables a firmware comparison.
