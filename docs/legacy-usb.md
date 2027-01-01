# Classic USB keyboards and mice

## Using a local profile

1. Connect the keyboard or mouse by USB. In **Devices**, open **Customize**, select an ordinary key or mouse input, and save an assignment.
2. In [Linked Games](guide.md#linked-games), select the exact program and choose the saved profile under **Local profiles**.
3. Review the actions and any skipped keys under **Local input profiles**. To try the link without a lasting approval, choose **This session only** before enabling it.

Keep UnSynapsed running. The program must have focus. On Windows, macOS and X11 the same key or button on **another** keyboard or mouse can also trigger the action. On Wayland only the selected Razer USB inputs are routed. A switch already remapped in firmware may send a different event. Games using raw input may ignore desktop mappings.

Windows uses the existing local input player. On macOS the player needs the usual input and accessibility permissions. Linux needs local X11 or [Wayland input setup](guide.md#wayland-input-setup). This feature adds no USB access rules, device input modes, firmware macros or onboard storage operations.

## Identifying older mouse revisions

For a wired Orochi 2011 (`0013`), DeathAdder 3.5G (`0016`) or DeathAdder 3.5G Black (`0029`), run `UnSynapsed --inventory`. The interface lines include a filtered USB product label and the device revision (`bcdDevice`) when available. These are USB descriptors. The revision alone cannot tell you the installed firmware or DPI. The original Orochi’s Bluetooth connection (`0014`) has a different interface.

These three wired models support local assignments. They stay outside the Synapse 4 dashboard totals. The [legacy mouse driver](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c) keeps DPI and polling values in memory. The DeathAdders send several settings together, and the Orochi packs polling and axis settings into [one report](https://github.com/openrazer/openrazer/blob/master/driver/razerchromacommon.c). UnSynapsed leaves these hardware settings alone because it cannot confirm the previous values from the mouse.

## Mice

The base set is **right click, wheel click, scroll up and scroll down**. Left click is protected. Some mice also have **Back and Forward**. These mean the desktop events for buttons 4 and 5 even if the physical switches are numbered differently. The table excludes side grids, sensitivity controls and tilt. Some [Naga and Mamba connections](#fixed-thumb-buttons-and-wireless-mice) have separate controls that require a specific USB input.

| Desktop inputs | USB product IDs and references |
| --- | --- |
| Base | `0001` and `0002` [Diamondback](https://www.dansdata.com/diamondback.htm), `0003` [Krait](https://dl.razerzone.com/master-guides/Krait/KraitOMG-ENG.pdf), `0009` [Habu](https://download.microsoft.com/download/2/d/c/2dc5a37c-bb49-4014-970f-08d99aa4d745/TDS_Habu_0704A.pdf) |
| Base | `0012` [Salmosa](https://dl.razerzone.com/master-guides/Salmosa/SalmosaOMG-ENG.pdf), `001C` [Abyssus 3500](https://dl.razerzone.com/master-guides/Abyssus/Abyssus3500OMG-RUS.pdf), `0035` [Krait 2013](https://dl.razerzone.com/master-guides/Krait2013/Krait2013OMG-ENG.pdf), `003C` [Abyssus 1800](https://dl.razerzone.com/master-guides/Abyssus/Abyssus1800OMG-ENG.pdf), `004E` [Taipan 3500](https://www.qudong.com/article/242998.html) |
| Base | `0020` [Abyssus 1800](https://dl.razerzone.com/master-guides/Abyssus/Abyssus1800OMG-ENG.pdf#page=4), `0032` [Ouroboros](https://dl.razerzone.com/master-guides/Ouroboros/OuroborosOMG-ENG.pdf), `0038` [DeathAdder 1800](https://dl.razerzone.com/master-guides/DA1800/DAOMG-ENG.pdf), `0041` [Naga Hex variant](https://dl.razerzone.com/master-guides/NagaHexv2/NagaHexV2-00000080-ENG.pdf), `0042` [Abyssus 2014](https://dl.razerzone.com/master-guides/Abyssus2014/Abyssus2014OMG-ENG.pdf) |
| Base | `004F` [DeathAdder 2000 alternate](https://rxtx.org/device/1532-004f-rz01-0145-gaming-mouse-deathadder-2000-alternate), `0054` [DeathAdder 3500](https://input.yesky.com/486/101200986all.shtml), `005B` [Abyssus V2](https://dl.razerzone.com/master-guides/RazerSynapse/AbyssusV2-00000091-en.pdf), `005E` [Abyssus 2000](https://dl.razerzone.com/master-guides/RazerSynapse/Abyssus2000-00000094-en.pdf) |
| Base plus Back and Forward | `0007` [DeathAdder](https://www.phoronix.com/review/641/2) [default events](https://www.esreality.com/post/1334185/deathadder-guide/), `000A` [Mamba wired](https://hardwaresecrets.com/razer-mamba-wireless-gaming-mouse-review/2/), `000D` [Diamondback 3G](https://dl.razerzone.com/master-guides/DB3G/DB3GOMG-ENG.pdf) |
| Base plus Back and Forward | `0005` [Boomslang CE](https://dl.razerzone.com/master-guides/BSCE/BSCEOMG-ENG.pdf), `000C` [Lachesis 4000](https://dl.razerzone.com/master-guides/Lachesis/LachesisOMG-ENG.pdf), `0017` [Imperator](https://dl.razerzone.com/master-guides/Imperator/ImperatorOMG-ENG.pdf), `001A` [Spectre](https://dl.razerzone.com/master-guides/Razer%20Spectre%20MasterGuide.pdf), `001E` [Lachesis 5600](https://wccftech.com/review/razer-lachesis-5600dpi-mouse-review/) |
| Base plus Back and Forward | `0022` [TRON](https://www.notice-facile.com/en/manual/919710/razer%2Btron), `002A` [The Old Republic](https://dl.razerzone.com/master-guides/SWTOR/SWTORGM-ENG.pdf), `004D` [DeathAdder Pro bundle](https://www.overclockers.ua/peripheral/razer-cynosa-pro-bundle/), `0101` [Copperhead](https://dl.razerzone.com/master-guides/Copperhead/CopperheadOMG-ENG.pdf#page=4) |
| Base plus Back and Forward | `0013` [Orochi 2011](https://dl.razer.com/master-guides/Orochi/OrochiOMGMAC-ENG.pdf#page=2), `0015` [Naga](https://dl.razerzone.com/master-guides/Naga/NagaS2OMG-ENG.pdf), `0016` [DeathAdder 3.5G](https://dl.razerzone.com/master-guides/DA3500/DA3500OMG-ENG.pdf), `001F` [Naga Epic](https://dl.razerzone.com/master-guides/Naga%20Epic%20OMG/NagaEpicOMG-ENG.pdf), `0024` [Mamba 2012 wired](https://dl.razerzone.com/master-guides/Mamba2012/Mamba2012OMG-ENG.pdf) |
| Base plus Back and Forward | `0029` [DeathAdder 3.5G Black](https://dl.razerzone.com/master-guides/DABlackEditionOMG-ENG.pdf), `002E` [Naga 2012](https://dl.razerzone.com/master-guides/Naga2012/Naga2012OMG-ENG.pdf), `002F` [Imperator 2012](https://dl.razerzone.com/master-guides/Imperator2012/Imperator2012OMG-ENG.pdf), `0034` [Taipan](https://dl.razerzone.com/master-guides/Taipan/TaipanOMG-ENG.pdf), `0036` [Naga Hex (Red)](https://dl.razerzone.com/master-guides/NagaHex/NagaHexOMG-ENG.pdf) |
| Base plus Back and Forward | `0037` [DeathAdder 2013](https://dl.razerzone.com/master-guides/DA2013/DA2013OMG-ENG.pdf), `0039` [Orochi 2013](https://dl.razerzone.com/master-guides/Orochi2013/Orochi2013OMG-ENG.pdf), `003E` [Naga Epic Chroma](https://dl.razerzone.com/master-guides/NagaEpicChroma/NagaEpicChromaOMG-ENG.pdf), `0040` [Naga 2014](https://dl.razerzone.com/master-guides/Naga2014/Naga2014OMG-ENG.pdf), `0043` [DeathAdder Chroma](https://dl.razerzone.com/master-guides/DAChroma/DAChromaOMG-ENG.pdf) |
| Base plus Back and Forward | `0044` [Mamba wired](https://dl.razerzone.com/master-guides/Mamba/MambaOMG-ENG.pdf), `0048` [Orochi wired](https://dl.razerzone.com/master-guides/Orochi2016/Orochi2016OMG-ENG.pdf#page=6), `004C` [Diamondback Chroma](https://dl.razerzone.com/master-guides/Diamondback/DiamondbackOMG-ENG.pdf), `005F` [DeathAdder 2000](https://dl.razerzone.com/master-guides/RazerSynapse/DeathAdder2000-00000095-en.pdf) |

Some editions share an ID. The [CrossFire DeathAdder 3500](https://input.yesky.com/486/101200986all.shtml) omits the side buttons, so `0054` only offers the base set. `0041` has appeared as both Naga Hex and Naga Hex V2. Only the common wheel and click events are mapped. The Ouroboros guide numbers its physical side buttons differently from the standard browser events.

## Naga Epic Chroma

**Customize → 12 buttons** includes the thumb grid on the cable `003E` and dock `003F`. In their factory configuration the buttons send the top row from **1** through **0**, then **−** and **=**. The wireless mouse also has the base inputs plus Back and Forward. The [Naga Epic Chroma guide](https://dl.razerzone.com/master-guides/NagaEpicChroma/NagaEpicChromaOMG-ENG.pdf#page=6) identifies the two top buttons as 5 and 4, wheel tilt as repeated scrolling and the thumb keys on page 10. If the driver reports only repeated vertical scrolling, the app cannot tell tilt and ordinary scrolling apart.

Use [Buttons on this mouse](guide.md#naga-epic-chroma-buttons) for the thumb grid on either connection and for the wireless pointer buttons. A connected dock alone cannot confirm that its mouse is awake. The session requires the selected USB unit and its original connection, with the mouse interface `00` for pointer events and keyboard interface `01` for thumb presses. Interface `02` can also identify as a keyboard and stays out. The public [wired](https://us.forums.blizzard.com/en/wow/t/game-freeze-and-memory-leak/590123?page=2) and [dock](https://us.forums.blizzard.com/en/wow/t/patch-butchering-fps/124106) device listings show these USB interfaces. RazerHid's USB entries in Mac Synapse 2 version 1.87 distinguish the keyboard on `01` from the separate interface on `02` for both products.

For these extra actions, Windows keeps the original input and adds the chosen action. Wayland requires access to the matching event devices for replacement. On macOS and X11 these extra actions can be edited only. Existing wired pointer assignments still use the ordinary local profile. No mouse or dock settings are written by these assignments.

To [disable scrolling](guide.md#naga-epic-chroma-buttons) up or down on the dock, use **Standard** and start **Local button playback** separately. This affects **all mice** on Windows, macOS and X11 while the chosen program has focus, even if the wireless mouse sleeps. Wayland requires the receiver’s matching mouse input. Unplugging the receiver ends the session.

## Fixed thumb buttons and wireless mice

These connections also use [Buttons on this mouse](guide.md#naga-epic-chroma-buttons). Check the USB ID first. Where the mouse has a **123 / Num** switch underneath, set it to **123**. Only the factory number row is supported. The **Num** setting sends different keys. The Naga Hex has a ring of six buttons. The other fixed grids have twelve. The editor shows the front of the mouse at the top.

| Connection and guide | Required input | Session |
| --- | --- | --- |
| `0015` [Naga](https://dl.razerzone.com/master-guides/Naga/NagaS2OMG-ENG.pdf#page=6), `001F` [Naga Epic cable](https://dl.razerzone.com/master-guides/Naga%20Epic%20OMG/NagaEpicOMG-ENG.pdf#page=11) | Keyboard `01`, **123** | Windows or Wayland |
| `002E` [Naga 2012](https://dl.razerzone.com/master-guides/Naga2012/Naga2012OMG-ENG.pdf#page=7), `0036` [Naga Hex](https://dl.razerzone.com/master-guides/NagaHex/NagaHexOMG-ENG.pdf#page=7) | Keyboard `01`, collection `01`, **123** | Windows only |
| `0040` [Naga 2014](https://dl.razerzone.com/master-guides/Naga2014/Naga2014OMG-ENG.pdf#page=6) | Keyboard `02` | Windows or Wayland |
| `0025` [Mamba 2012 receiver](https://dl.razerzone.com/master-guides/Mamba2012/Mamba2012OMG-ENG.pdf#page=6), `0045` [Mamba RGB receiver](https://dl.razerzone.com/master-guides/Mamba/MambaOMG-ENG.pdf#page=6) | Mouse `00`, base plus Back and Forward | Windows or Wayland |

### Wheel tilt

**Tilt left** and **Tilt right** use USB mouse interface `00` on the [Naga 2014](https://dl.razerzone.com/master-guides/Naga2014/Naga2014OMG-ENG.pdf#page=6) (`0040`), Naga Epic Chroma (`003E`, `003F`) and [Mamba RGB](https://dl.razerzone.com/master-guides/Mamba/MambaOMG-ENG.pdf#page=6) (`0044`, `0045`). In the Naga top view, these are **8** and **9**. The thumb grid has its own **8** and **9**.

Mac Synapse 2 version 1.87 lists these mouse interfaces in RazerHid. Its mouse report handler separates tilt switches in bits 5 and 6 from vertical wheel steps. Windows can deliver these bits in [Raw Input](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rawmouse) on some drivers. Otherwise the app needs horizontal scroll events from that mouse. On Wayland the app uses the horizontal axis or, when the [razermouse driver](https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c#L6011-L6048) explicitly reports button mode, the corresponding tilt buttons. UnSynapsed leaves the driver mode alone.

The two Mamba receivers also offer the same separate [scroll direction controls](guide.md#naga-epic-chroma-buttons) as the Naga Epic Chroma dock.

Connection IDs follow the Windows Synapse 2 device list and the interface numbers in Mac Synapse 2 version 1.87's RazerHid entries. Public Windows listings also identify the [Naga](https://us.forums.blizzard.com/en/hearthstone/t/major-framerate-drops-on-pc-windows-10/7997), [Naga Epic](https://community.telltale.com/discussion/27314/jurassicpark100-exe-has-stopped-working), [Naga 2014](https://us.forums.blizzard.com/en/wow/t/outdated-driver/185429) and [Mamba RGB](https://us.forums.blizzard.com/en/wow/t/as-soon-as-i-log-immediate-black-screen/133586) interfaces. The [Naga 2012](https://forums.elderscrollsonline.com/en-gb/discussion/118351/new-performance-fps-issues-hotfix) and [Naga Hex](https://us.forums.blizzard.com/en/overwatch/t/crash-when-l-try-to-load-overwatch/120095) require the exact `MI_01&Col01` keyboard. The current Linux input path cannot verify that collection. Other editions and unconfirmed collections stay outside the session.

## Keyboards

These layouts show the ordinary US keys described in the linked references. Escape, modifier, system and lock keys stay protected. Dedicated macro columns, Fn combinations, touch panels and proprietary keys are outside this mapping. A local Hypershift layer starts from the ordinary key events. It does not enable the keyboard's native Fn commands or recording mode.

| USB product IDs and references | Layout |
| --- | --- |
| `0019` [Marauder](https://dl.razerzone.com/master-guides/Razer%20Marauder%20MasterGuide.pdf#page=2) | Main block and function keys. The shared navigation and number pad is omitted. |
| `0023` [TRON](https://dl.razerzone.com/master-guides/Razer%20Tron%20Keyboard%20MasterGuide.pdf#page=2) | Fixed keyboard only. The number pad can be detached or moved. |
| `002B` [The Old Republic](https://dl.razerzone.com/master-guides/SWTOR/SWTORGK-ENG.pdf#page=4) | Main keys and navigation. The three special keys above Insert are omitted. |
| `0102` [Tarantula](https://dl.razerzone.com/master-guides/Razer_Tarantula_MasterGuide.pdf#page=5), `0105` and `0106` [ProType](https://www.macworld.com/article/193074/razerprotype.html) | Two columns of navigation keys, tall Delete and [Insert above the number pad](https://techgage.com/article/razer_pro_solutions_proclick_v16_and_protype/3/). |
| `0109` [Lycosa](https://dl.razerzone.com/master-guides/Lycosa/LycosaOMG-ENG.pdf), `010B` [Arctosa](https://dl.razerzone.com/master-guides/Rzr_Arctosa_WebOnline_Eng.pdf), `0200` [Reclusa](https://download.microsoft.com/download/2/5/4/25448DEA-C8A1-4A9E-BE7F-434BA431CF4D/TDS_Reclusa.pdf) | Full size with both Windows keys protected. |
| `0110` [Cyclosa](https://dl.razerzone.com/master-guides/CyclosaOMG-ENG.pdf), `0119` and `011F` [DeathStalker Essential](https://dl.razerzone.com/master-guides/DeathstalkerEssential/DeathstalkerE2014OMG-ENG.pdf), `020D` [Cynosa Pro](https://dl.razerzone.com/master-guides/CynosaPro/CynosaProOMG-ENG.pdf), `020E` [Cynosa](https://dl.razer.com/master-guides/Cynosa/CynosaOMG-ENG.pdf), `0219` [BlackWidow X](https://dl.razerzone.com/master-guides/RazerSynapse/BlackWidowX-00000537-en.pdf) | Full size. |
| `021B` [BlackWidow X Tournament Edition](https://dl.razer.com/master-guides/BWXTE/RazerBlackWidowXTournamentEdition-en.pdf) | Tenkeyless. |
| `010D` [BlackWidow Ultimate 2012](https://dl.razerzone.com/master-guides/BWU/BWUOMG-ENG.pdf), `010E` [BlackWidow Stealth Edition](https://dl.razerzone.com/master-guides/BW/BWOMG-ENG.pdf), `010F` [Anansi](https://dl.razerzone.com/master-guides/Anansi/AnansiOMG-ENG.pdf) | Full-size main keys. Macro and thumb rows are excluded. |
| `0118` [DeathStalker](https://dl.razerzone.com/master-guides/Deathstalker/DeathstalkerOMG-ENG.pdf), `0202` [DeathStalker Expert](https://www.pccasegear.com/products/22074/razer-deathstalker-expert-gaming-keyboard), `0204` [DeathStalker Chroma](https://dl.razerzone.com/master-guides/DeathstalkerChroma/DeathstalkerChromaOMG-ENG.pdf) | Full size. |
| `0214` [BlackWidow Ultimate 2016](https://dl.razerzone.com/master-guides/BWU2016/BWU2016OMG-ENG.pdf), `0217` [BlackWidow X Ultimate](https://dl.razerzone.com/master-guides/RazerSynapse/BlackWidowXUltimate-00000535-en.pdf), `021F` [Ornata](https://dl.razerzone.com/master-guides/RazerSynapse/Ornata-00000543-en.pdf) | Full size. |
| `021A` [BlackWidow X Tournament Edition Chroma](https://dl.razerzone.com/master-guides/RazerSynapse/BlackWidowXTournamentEditionChroma-00000538-en.pdf) | Tenkeyless. |

## Laptops, keyboard docks and keypads

The diagrams show the factory keyboard events you can use in a local profile. In particular, a keypad's W and a keyboard's W send the same desktop key. The older pads below do not use the separate Tartarus V2 or Pro switch interface.

| USB IDs and references | Layout and limits |
| --- | --- |
| `011D` [Blade 14 (2013)](https://dl.razerzone.com/master-guides/Blade142013/Razer%20Blade%20Master%20Guide%20ENG.pdf#page=24), `020F` [Blade QHD](https://dl.razerzone.com/master-guides/RazerSynapse/Blade-RZ09-01652-en.pdf#page=14), `0224` [Blade (Late 2016)](https://dl.razerzone.com/master-guides/RazerSynapse/Blade-RZ09-0195-en.pdf#page=13) | Compact keyboard with half-height arrow keys. |
| `0205`, `0220`, `022D`, `0232` [Blade Stealth](https://dl.razerzone.com/master-guides/RazerSynapse/BladeStealth-RZ09-01964-en.pdf#page=14) and [2017 revision](https://dl.razerzone.com/master-guides/RazerSynapse/BladeStealth-00000544-en.pdf#page=14) | Same compact layout for the main keys. |
| `0210`, `0225`, `022F` [Blade Pro](https://dl.razerzone.com/master-guides/RazerSynapse/BladePro-00000549-en.pdf#page=11) | Full-height arrows. The trackpad and roller are outside this layout. |
| `011E` [Edge Keyboard Dock](https://dl.razerzone.com/master-guides/Edge/EdgeKeyboardDockOMG-ENG.pdf#page=4) | Up sits to the right of Shift. The two status indicators and Fn functions stay unavailable. |
| `0111` [Nostromo](https://manuals.plus/m/61a5dfacc528d3080f4b998a7b4ca49e487f712558f787376842dd7a9bd0a2dd.pdf#page=5) | Keys 1–14 and thumb key 15 (Space). The wheel, directional pad and key 16 are omitted. |
| `0201` [Tartarus](https://dl.razerzone.com/master-guides/Tartarus/TartarusOMG-ENG.pdf#page=7), `0208` [Tartarus Chroma](https://dl.razerzone.com/master-guides/TartarusChroma/TartarusChromaOMG-ENG.pdf#page=7) | Three rows, Space and standard arrow key events. |
| `0113` [Orbweaver](https://dl.razerzone.com/master-guides/Orbweaver/OrbweaverOMG-ENG.pdf#page=14), `0207` [Orbweaver Chroma](https://dl.razerzone.com/master-guides/OrbweaverChroma/OrbweaverChromaOMG-ENG.pdf#page=14) | Four rows including the [top row](https://lanoc.org/review/input-devices/razer-orbweaver?showall=1), Space and standard arrow key events. |

Modifiers and lock keys are shown for orientation. On the keypads with arrow events, pressing two directions produces the pair of keys when the firmware sends both. These profiles cannot distinguish a diagonal as an extra independent button.

**Customize → Keymap** groups up to eight maps, matching the limits in the [Nostromo](https://dl.razerzone.com/master-guides/Nostromo/NostromoOMG-ENG.pdf#page=9), [Orbweaver](https://dl.razerzone.com/master-guides/Orbweaver/OrbweaverOMG-ENG.pdf#page=13), [Orbweaver Chroma](https://dl.razerzone.com/master-guides/OrbweaverChroma/OrbweaverChromaOMG-ENG.pdf#page=13), [Tartarus](https://dl.razerzone.com/master-guides/Tartarus/TartarusOMG-ENG.pdf#page=11) and [Tartarus Chroma](https://dl.razerzone.com/master-guides/TartarusChroma/TartarusChromaOMG-ENG.pdf#page=11) guides. Assign **Switch Keymap** on Standard and [review the local profile](guide.md#keypad-keymaps) for the program where you want it to work. A held key releases the action it started, even if you change maps in between.

## Identifying a device

Four older Bluetooth IDs are recognized when the OS exposes them through HID. These IDs identify the device without enabling the wired model’s assignments, lighting or profile writes. The Turret keyboard can still show the standard local Snap Tap panel.

| Bluetooth ID | Device | Evidence |
| --- | --- | --- |
| `0014` | Original Orochi | Mac Synapse 2 1.87 registers the Orochi BT Mouse on an L2CAP channel. The wired ID is `0013`. |
| `0056` | Orochi RGB | The Windows Synapse 2 list calls this connection “Dock”. The Mac Scuttle Bluetooth LE entry identifies the transport. The wired ID is `0048`. |
| `0049` and `0206` | Original Turret mouse and keyboard | [Turret driver hardware IDs](https://www.drivermax.com/download/Razer-Turret-Razer-Inc-4598368-1-models.htm) list both under the Bluetooth HID service (1812). The USB receiver is `004A`. |

The [USB ID list](https://github.com/usbids/usbids/blob/master/usb.ids) for vendor `1532` supplies historical product names. Where available, the catalog checks these against Razer’s `Synapse2Devices.xml` from Synapse Config 3.5.0930.091604, the USB entries in `RazerHid/Info.plist` from Mac Synapse 2 version 1.87 and [public USB descriptors](https://github.com/linuxhw/LsUSB). For example, `0119` is a DeathStalker Essential. The 2014 edition `011F` is called Essential Lite in the Windows list.

The original Mamba `000F`, Naga Epic `0021`, The Old Republic `0031`, Ouroboros `0033` and Turret `004A` docks are identified only. A dock can be present while its mouse is absent. The Reclusa's internal USB hub `0103` is excluded. Its keyboard is `0200`.

The DeathAdder TP `004B` and BlackWidow X Ultimate SE `0218` are identified, but their individual input layouts still need confirmation.
