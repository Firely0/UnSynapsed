# Wayland focus helpers

These optional helpers let **Linked Games** follow the focused window and let fullscreen rules follow the active application on GNOME Shell and KDE Plasma. Sway, Hyprland and niri provide their own window information. You can skip the helpers on any desktop if you only want **While running** to switch profiles when a game starts and closes.

## Get the files

In **Settings > Devices > Wayland > GNOME and Plasma focus helpers**, choose a parent folder and select **Export**. Open the new `focus-helpers` folder.

From a terminal, you can also run this command as your normal desktop user from the folder containing UnSynapsed. For an AppImage, substitute its filename.

```sh
./UnSynapsed --export-wayland-focus ./focus-helpers
cd ./focus-helpers
```

Use a new destination for each export. Both methods copy the bundled files locally and leave your desktop configuration alone. The export includes installable packages and their source files. A source checkout includes the source folders under `integrations/wayland/`.

## GNOME Shell 45 and newer

In the exported folder, use GNOME’s extension tool. If you are installing from the source tree, run `gnome-extensions pack ./gnome` first.

```sh
gnome-extensions install ./focus@unsynapsed.remesis.github.io.shell-extension.zip
```

Sign out and back in, then enable **UnSynapsed Focus** in Extensions. You can also run `gnome-extensions enable focus@unsynapsed.remesis.github.io`. GNOME checks compatibility with your Shell version. Use the same extension manager to disable or remove it.

## KDE Plasma 5.27 or 6

1. In KDE **System Settings**, search for **KWin Scripts**.
2. Choose **Install from File** and select `UnSynapsed-Focus.kwinscript` in the exported folder. If it does not appear in the list, reopen **KWin Scripts**.
3. Enable **UnSynapsed Focus** and choose **Apply**. You can disable or remove it from the same page.

If you prefer the terminal or have a source checkout, run `kpackagetool6 --type KWin/Script --install ./kwin` from the folder containing `kwin/`, then enable it in **KWin Scripts**. For Plasma 5.27, use `kpackagetool5`. To remove the script from a terminal, run `kpackagetool6 --type KWin/Script --remove unsynapsed-focus` or its Plasma 5 equivalent.

## Check a link

In **Linked Games**, select the game executable. To use a profile saved on a device, choose **Read onboard slots** under **Onboard profiles, audio and lighting**, select its slot and choose **While focused**. Save the link. Switch between the game and another window. A game that hides its process identity may need **While running** for output changes. Focus-dependent input requires a verified executable and an active, unlocked login session. External shortcuts, input permissions and screen sharing have their own approvals.

If **While running** works but **While focused** does not, open **Settings > Devices > Wayland**, choose **Check Wayland** and look at **Focused application**.

- **Unavailable** · Check that the focus helper is enabled in the same desktop session as UnSynapsed.
- **Detected** · UnSynapsed can identify the current window. In **Linked Games > Running programs**, check that each link points to the executable that owns the game window.

**Access denied** beside `/dev/input/event*` or `/dev/uinput` concerns local input. Switching existing onboard slots, audio or lighting does not need those permissions. The setup command under **Linux device permissions** manages the device’s control interface separately.

The helpers run inside the shell. They send the focused process ID, a temporary focus counter and fullscreen state over the local session bus only when a listener is present. They never send titles, document names, keystrokes or screen contents. UnSynapsed verifies the shell against the Wayland display and resolves the executable locally. Closing UnSynapsed stops the listener. On KDE the installed script periodically checks whether the listener is present.

## Optional pointer support

Skip this step for normal app switching, shortcuts and fixed positions on a selected monitor.

- **Hyprland** supplies the active window, output and cursor position directly during movement recording and relative playback. No helper is needed. Keep the pointer on the display with the focused window.
- **Sway and niri** can identify the focused application. They do not provide all the coordinates UnSynapsed needs for movement recording and relative playback. Choose a fixed position or turn movement off.
- **GNOME and Plasma** need the optional pointer data for movement recording and relative playback. Export the helpers **with** pointer support before installing one.

```sh
./UnSynapsed --export-wayland-focus ./focus-helpers --pointer
```

Use a new directory and install or update just the helper for your desktop. To update an existing install, disable it first. On GNOME, use `gnome-extensions install --force` with the new zip and sign out and back in. On KDE, use `--upgrade` in place of `--install`. Enable the updated helper. Its description should mention the pointer position. The default export leaves pointer support off. While a recording or playback action requests positions in a verified window, the helper can include the cursor position, monitor bounds and window frame in its local reports about every 16 ms. Requests expire after 350 ms without demand or when focus changes. Playback uses the latest sample. Recording keeps the movement you chose to include in the take. The helper writes no log and cannot grant input control, clipboard or screen sharing permissions.
