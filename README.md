<p align="center">
  <img src="assets/sidewinder.png" alt="UnSynapsed Sidewinder logo" width="96" height="96">
</p>
<h1 align="center">UnSynapsed</h1>

UnSynapsed is an open-source alternative to Razer Synapse for **Windows, macOS, and Linux**. Configure your devices, manage profiles, and edit macros from a single desktop app written in Rust.

**Your profiles and macros stay on your computer.** UnSynapsed works offline, requires no account, and collects no telemetry.

Support varies by model, connection and operating system. Hardware testing is ongoing, and some [Windows remaps](docs/guide.md#windows-input-support) require an optional input filter. This page describes the current source. Check the [latest release notes](https://github.com/remesis/UnSynapsed/releases/latest) for changes included in the download.

## Screenshots

<p align="center">
  <a href="docs/screenshots/dashboard.png"><img src="docs/screenshots/dashboard.png" alt="Check battery levels for your mouse, keyboard and headset" width="49%"></a>
  <a href="docs/screenshots/mouse-performance.png"><img src="docs/screenshots/mouse-performance.png" alt="Set the Naga V3 Pro to 8,000 Hz through a Mouse Dock V2 Pro" width="49%"></a>
  <a href="docs/screenshots/chroma-studio.png"><img src="docs/screenshots/chroma-studio.png" alt="Build a lighting gradient in Chroma Studio" width="49%"></a>
  <a href="docs/screenshots/virtual-surround.png"><img src="docs/screenshots/virtual-surround.png" alt="Position virtual speakers for a BlackShark V3 Pro" width="49%"></a>
</p>

## What you can do

- **Customize controls.** Remap buttons, assign shortcuts, and set up a second layer with HyperShift.
- **Switch profiles.** [Link local profiles to an app](docs/guide.md#linked-games) or [store profiles on supported devices](docs/guide.md#storing-profiles-on-the-device) for use with UnSynapsed closed.
- **Build macros.** Record keystrokes and clicks, drag actions to reorder them, fine-tune delays, and add loops or call another macro. Check [where a macro runs](docs/guide.md#macros-in-games) before using it in a game.
- **Tune performance.** Set DPI stages, adjust scrolling, and switch polling rates when a game runs in full screen.
- **Route app audio.** Listen to games, movies and other apps in [virtual surround](docs/system-audio.md) on stereo headphones. Discrete surround needs a multichannel playback source. PipeWire can create a temporary 7.1 output. [Height audio](docs/system-audio.md#height-audio) requires a source with 12 labeled channels.
- **Manage lighting and power.** [Import Synapse 3 or 4 lighting](docs/guide.md#import-studio-lighting), [match your lights to the screen](docs/guide.md#ambient-in-chroma-studio), [let compatible games control RGB](docs/game-lighting.md), and set brightness, sleep and low-battery thresholds. You can [leave lighting to another RGB app](docs/guide.md#desktop-preferences) for one connection or all devices.

Search the [device catalog](https://remesis.github.io/UnSynapsed/) by model or USB ID to see what works on your operating system. You can also check **Devices & Modules** in the app, [scan paired Bluetooth devices](docs/guide.md#bluetooth) or [explore lighting, audio and cooling controls](docs/controls.md).

If a setting doesn’t stick, check [what the save message means](docs/guide.md#checking-a-save) and [preview a device report](docs/guide.md#copy-a-device-report) before sharing it.

Compatible game lighting and audio processing run inside UnSynapsed. Developers can also use the optional [native Chroma kit](integrations/chroma/README.md). Games that require Razer’s signed runtime need support from their developer.

## Get started

### Download a signed build

The easiest setup is to grab a portable archive from the [latest release](https://github.com/remesis/UnSynapsed/releases/latest).

1. Choose the `UnSynapsed-` archive for your system and processor. Use the Windows `.zip` or the Linux or macOS `.tar.gz`. Skip the **Source code** downloads.
2. [Verify the download](docs/guide.md#verify-a-download) and extract the archive.
3. Open `UnSynapsed.exe` on Windows or run `./UnSynapsed` on Linux and macOS.

Each archive and standalone binary has a detached Ed25519 signature. The app checks for updates only when you ask.

For a single file on Linux x64, see [Run the AppImage](docs/guide.md#run-the-appimage).

On Linux, if a device appears but settings report `Permission denied`, follow [Linux device permissions](docs/guide.md#linux-device-permissions). On Wayland, see [Linked Games and game input](docs/guide.md#wayland-input-setup) and [shortcut permissions](docs/guide.md#wayland-shortcut-source).

### Build from source

Install [Rust and the tools for your platform](docs/guide.md#building), then build and launch the app from the repository root.

```sh
cargo run --release --locked
```

## Import profiles and macros

On first launch, review **Connected hardware** and choose **Import profiles and macros…** to bring over [Synapse 4 profiles](docs/guide.md#moving-device-profiles-from-synapse-4) or pick a local macro library. You can read installed Synapse 4 profiles on Windows and macOS, or open a copied database on any platform.

For [Synapse 2 assignments](docs/guide.md#migrating-from-synapse-2) and [Synapse 3 profiles](docs/guide.md#migrating-from-synapse-3), open **Settings > Profiles > Migrate Synapse 2 or 3**. [Macro import](docs/guide.md#importing-macros) supports Synapse 2, 3 and 4, Logitech, Corsair, SteelSeries, ROCCAT, Turtle Beach Swarm II and Glorious CORE.

Choose **Review import** to see what will be added or skipped. You can select individual macros from a detected library without exporting them first, or open an export file. Your original files and device settings stay unchanged.

Prefer to start fresh? Choose **Continue to Dashboard** on the hardware page. You can [reopen setup](docs/guide.md#first-launch) anytime under **Settings > Profiles > Open setup**.

Use [Portable backup (beta)](docs/guide.md#portable-backup-beta) to export supported profiles, macros and lighting. Preview the contents and skipped items before restoring to a new folder or merging into your current workspace. Keep the original workspace.

## Supported languages

On first launch, UnSynapsed uses your system’s first supported language or falls back to English. Use the flag next to **Devices & Modules** to switch languages. UnSynapsed remembers your choice.

| English name | Native name |
| --- | --- |
| English | English |
| French | Français |
| Italian | Italiano |
| German | Deutsch |
| Spanish (Spain) | Español (España) |
| Portuguese (Brazil) | Português (Brasil) |
| Russian | Русский |
| Polish | Polski |
| Ukrainian | Українська |
| Turkish | Türkçe |
| Japanese | 日本語 |
| Simplified Chinese | 简体中文 |
| Traditional Chinese | 繁體中文 |
| Korean | 한국어 |
| Thai | ภาษาไทย |
| Romanian | Română |

---

[User guide](docs/guide.md) · [Device compatibility](docs/catalog-audit.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)

UnSynapsed is an independent project unaffiliated with Razer.
