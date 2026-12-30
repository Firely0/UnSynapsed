# System audio and virtual 7.1

[User guide](guide.md) · [Device audio controls](controls.md#headsets-and-speakers)

Use **Settings > Audio** to listen to games, movies and other apps through headphones. This works independently of the device catalog. You can use ordinary stereo headphones without a Razer device or a Synapse installation.

**Set up one 7.1 playback source and leave it running.** Stereo, 5.1 and 7.1 can play back to back without a mode change. A source with twelve individually assigned PCM channels can also carry [7.1.4 height audio](#height-audio). Your player has to send the individual channels. UnSynapsed turns the incoming channels into a stereo headphone mix. System-wide playback covers apps using that source. An app pinned to another output can bypass it.

## First listen

1. Lower the volume on both outputs. Stop other monitoring sessions. Disable any second headphone surround effect to avoid processing the same sound twice.
2. Select **Refresh devices** and choose your headphones. **Test 7.1** plays a quiet sweep for each position, starting at front left, moving clockwise and ending with the subwoofer. This checks the headphone mix. To check the source, play a surround track and watch **Input channels**.
3. Set up the playback source for [Windows](#windows), [macOS](#macos) or [Linux](#linux). Select **Use as the system default until stopped** if you want apps that follow the system default to use this route. Leave it clear to choose the source in individual apps.
4. Choose **Start**. Play something and check **Input channels**. If an app still uses its old output, reopen the player or change its audio device.
5. Choose **Stop** when finished. Playback can continue while UnSynapsed is in the tray. Quit the app to end the session. When UnSynapsed changes a default temporarily, it tries to restore the previous output on Stop and leaves later manual changes alone. If a device disconnects or the app exits unexpectedly, check the output in system sound settings.

UnSynapsed remembers your sound adjustments and the devices from the last successful session locally. The first **Refresh devices** after restarting can select those devices again by their identifiers. Device names, player names and permission to change the system default are never saved here. Starting the app or opening a profile never starts audio capture. UnSynapsed processes audio in memory. It does not save the audio, send it over the network or install an audio driver.

## Check surround setup

Turn on **Check surround setup** above the channel meters for a checklist that follows your selections.

1. Confirm the headphone name. Run **Test 7.1** or **Test 7.1.4**. Mark the listening check only if you heard every position. If a position is missing, stop playback and repeat it under **Speaker positions**. Device refresh, errors and changes to the mix clear the listening check.
2. Choose **Start**, then select the displayed source as the player's output. **Check app routing** asks the OS once for active apps attached to that source. Names disappear after eight seconds. Indirect or protected streams may be absent. Linux needs the local [pactl sink-input listing](https://github.com/pulseaudio/pulseaudio/blob/master/src/utils/pactl.c) for this check. A macOS session limited to one app shows only that selection.
3. Use **App audio > Refresh apps** while the player is active. On Windows, **Use playback source** fills the app's output selector. Review the choice and choose **Save app output** to make the change in Windows, or **Cancel** to discard it. On PipeWire, select a playing stream to move it for this session. Reopen the player if needed.
4. Check **Input channels** for the opened speaker map. **Recent input** lists the lanes with signal in the last three seconds. A quiet passage can leave some blank. Try a track with known surround audio. If the source itself is stereo, choose a mapped multichannel source. If all meters stay quiet, check mute, your app's output, shared mode and PCM decoding.

The guide does not start playback, change a device or save any app names. A successful channel test checks the headphone path. The meters and app check help you verify what the player sends.

## Windows

Choose a physical device for **Headphones** and a different endpoint for **Playback source**. In any other mixer, turn off routes that send the headphones back to the source to prevent feedback. Examples include a spare HDMI audio output that supports surround or a separately installed multichannel virtual cable. For a virtual cable, select the playback end. A physical source can still play out loud. Use an unused endpoint or lower the physical amplifier independently. Muting the source in Windows can silence the monitor too.

1. Choose **Open Windows Sound Properties** in UnSynapsed. Under **Playback**, select the source and choose **Configure**. Use **7.1 Surround** if available. Some devices expose the format in **Properties > Advanced**. Select shared PCM playback.
2. Refresh devices in UnSynapsed. Check **Source channels** before starting. A two-channel source can carry stereo only. The app needs [assigned speaker positions](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/channel-mask) for multichannel playback. Choose standard 7.1 surround with separate side and back speakers. Unlabeled multichannel streams and front-wide 7.1 are excluded.
3. Use the temporary default for general playback or select the source in the player. [Windows loopback](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording) reads the shared playback mix. It can include other signed-in users playing audio on that output. Use an unshared source. Loopback stops on a console user switch. Exclusive or protected playback can be unavailable.

If you already use [VB-CABLE on Windows 10 or 11](https://vb-audio.com/Cable/VBCABLE_ReferenceManual.pdf#page=6), choose the **CABLE Input** speaker device with a **Configure** button. The separate Line Out endpoint can have a different layout. Both start in stereo. Set the speaker device to 7.1 and check that UnSynapsed sees eight channels. Before joining a call, check the default microphone and the input selected in your chat app. Selecting **CABLE Output** as a microphone can share your desktop audio.

For individual programs, start the program playing audio and choose **App audio > Refresh apps**. You can adjust volume and mute. To assign a device, choose **App output > Save app output**. Windows remembers these choices after Stop. Select **System default** and save to clear a saved assignment. When Windows cannot confirm the assignment, use Windows Volume Mixer.

The temporary default switch leaves the communications role alone. Keep UnSynapsed itself on **System default** in Windows Volume Mixer. A [per-app output preference](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/default-audio-endpoint-selection#basic-algorithm-for-default-audio-endpoint-selection) can hide the system default. If the app cannot confirm the default, leave the temporary switch off and select the playback source in your player instead.

## macOS

On macOS 14.2 and later, choose a separate playback device with a supported speaker layout. Allow [system audio recording](https://support.apple.com/guide/mac-help/mchld6aa7d23/mac) if macOS asks. If the input meters stay silent, check that permission before switching devices. The original output can still be heard while you monitor it. For eligible headsets with a microphone, UnSynapsed checks the stream direction and taps only the playback stream. Keep the source and headphones connected. Use a separate physical headphone output. An aggregate or multi-output device could route audio straight back to the source.

For multichannel sources, choose **Open Audio MIDI Setup** and [assign speakers](https://support.apple.com/guide/audio-midi-setup/set-external-speakers-stereo-surround-sound-ams1005/mac). Set the stereo left and right channels to the same front pair as the surround layout. The renderer follows named front, center, subwoofer, side and back channels, including layouts with fewer than eight speakers. Unknown, duplicate, wide, center-back and incomplete height assignments are unavailable.

For a silent source, UnSynapsed supports the original [BlackHole 16ch](https://github.com/ExistentialAudio/BlackHole) virtual loopback if you installed it separately. Select it to see the channel numbers for your current speaker layout. If you change the assignments, refresh the devices before starting again.

- With the [factory speaker labels](https://github.com/ExistentialAudio/BlackHole/blob/master/BlackHole/BlackHole.c#L2642-L2668), front left and right use channels 1 and 2, center uses 3, LFE uses 4, back left and right use 5 and 6, and side left and right use 10 and 11. If your player sends sound to channels 7–9 or 12–16, monitoring stops so you can correct the layout.
- To set your own positions, select BlackHole 16ch in [Audio MIDI Setup](https://support.apple.com/guide/audio-midi-setup/ams1010/mac), choose **Configure Speakers**, select 7.1 surround, assign eight speakers and leave unused channels unassigned. Refresh devices in UnSynapsed. Named assignments take priority even when channels are skipped.
- If macOS supplies no speaker names, UnSynapsed displays **Manual** and the order below. Use these assignments for the first eight channels and leave the rest unused.

| Channel | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Position | Front left | Front right | Center | LFE | Back left | Back right | Side left | Side right |

Keep both sides of BlackHole at 16 channels and the same sample rate. If the device reports a separate stereo pair, assign it to the same channels as the front left and right speakers. The virtual return is an audio input, so macOS may ask for microphone permission. This path opens the selected virtual return only.

For one player, play audio on the source and select **Find playing apps**. Select a running player. If available, **Redirect this app to headphones only** temporarily silences the original path for that player while UnSynapsed processes it. Keep both output levels low. The original output plays during startup and can resume if the session stops. Changing players, rescanning or reconnecting requires a new selection. Some browser helper processes cannot be selected individually.

On eligible stereo outputs, **Process this stereo output in place (experimental)** uses a private [Core Audio tap](https://developer.apple.com/documentation/coreaudio/catapmutebehavior). Start playback before selecting **Start**. This can also affect alerts if you select all apps. Playback has a small delay and can return at system volume. For discrete surround, use a separate multichannel source.

## Linux

On PipeWire with `pipewire-pulse`, a temporary output requires the package that provides `/usr/bin/pw-cat`. Select your physical headphones and choose **Start**. UnSynapsed creates a temporary **UnSynapsed 7.1** playback device with eight [mapped channels](https://docs.pipewire.org/page_pulse_module_null_sink.html). Choose it in the player or use the temporary default.

For a separate source on PipeWire, check **Use an existing playback output**. If the temporary output is unavailable or you use native PulseAudio, UnSynapsed offers existing outputs directly. Monitoring an existing output works without `pw-cat` or `pactl`. Select a suitable source and a separate physical headphone output. The original source can still be audible. Network sinks, ambiguous routes and unverified speaker maps are unavailable.

Both options can use the source as the temporary system default. Leave that box clear to select it only in a player or your desktop mixer.

If a stereo track sounds louder, turn the volume down and check **Input channels**. A player or sound server can copy stereo into the rear or height channels before UnSynapsed receives it. Those copies can add up in the headphone mix. The meters show the signal the app receives. UnSynapsed keeps all incoming channels because a surround track can intentionally carry the same sound in several speakers. Disable upmixing in the player or desktop mixer to keep the original layout.

On PipeWire with `/usr/bin/pactl` installed, you can move a stream into a running session. Start playback, choose **App audio > Refresh apps** and check the player. Clear the checkbox to return the stream. Stop the session before closing the player so its original output is still available for restoration. Volume and mute changes may persist in the desktop mixer. On a native PulseAudio server, use the desktop mixer to move individual streams.

### Optional source for native PulseAudio

If you use native PulseAudio and have only one playback device, you can create a silent eight-channel source with [`pactl`](https://manpages.ubuntu.com/manpages/noble/man1/pactl.1.html). PipeWire users can use the temporary output above. Run these commands in your own desktop session without `sudo`. Keep this terminal open and note the module number.

```sh
server="unix:${XDG_RUNTIME_DIR:?}/pulse/native"
id=$(pactl --server="$server" load-module module-null-sink \
  sink_name=Surround71 sink_properties=device.description=Surround71 \
  format=float32le rate=48000 channels=8 \
  channel_map=front-left,front-right,front-center,lfe,rear-left,rear-right,side-left,side-right)
printf '%s\n' "$id"
```

Choose **Refresh devices** and use **Surround71** as the playback source. The module stays loaded after you quit UnSynapsed, until you remove it or the audio server restarts. PulseAudio can remember where you routed apps.

To remove it, stop the session and return the default output and any individual apps to your headphones. Check `pactl --server="$server" list short modules` for the module number next to `sink_name=Surround71`. If it still matches the number above and the server has not restarted, run this in the same terminal.

```sh
pactl --server="$server" unload-module "$id"
```

Use the current numeric ID of your own sink. Unloading by module name can remove other virtual outputs.

## Movies and browsers

Monitoring adds a short delay. The renderer normally buffers about 40 ms, plus the delay from audio devices and the operating system. Large audio blocks can increase it. If dialogue and picture seem out of sync, adjust audio synchronization in your player or try wired headphones.

In [VLC](https://docs.videolan.me/vlc-user/desktop/3.0/en/gettingstarted/desktopoverview/windows_and_linux/menu_bar.html), select the surround **Audio Track** and the playback source under **Audio Device**. Let VLC decode the track to multichannel PCM. Disable encoded passthrough to an external decoder and avoid forcing stereo in the player.

A browser can deliver multiple channels, but the service, browser, codec and operating system decide which track it gets. [YouTube lists specific devices for 5.1 playback](https://support.google.com/youtube/answer/11904456?hl=en). A video title or a 7.1 output setting alone cannot tell you what the browser sent.

- **FL and FR** are front left and right. **C** is the center, often used for dialogue. **LFE** carries low-frequency effects. **BL/BR** and **SL/SR** are the back and side pairs.
- The meters show activity before processing. A stereo video can light only FL and FR on an eight-channel output. A 5.1 track can use either the side or the back pair. Quiet passages need not use every speaker.
- **Widen stereo sources** optionally adds space to stereo. It backs off when discrete surround is present and waits briefly before resuming. It cannot recover a discarded surround track. Widening never lights extra input meters.

## Height audio

Choose an existing source that can deliver 7.1.4 PCM. The eight conventional channels need separate side and back pairs. **TFL** and **TFR** carry top front left and right. **TBL** and **TBR** carry top back left and right. An unlabelled twelve-channel device is insufficient.

- Windows checks the [PCM speaker mask](https://learn.microsoft.com/en-us/windows/win32/api/mmreg/ns-mmreg-waveformatextensible) for these twelve positions (`0x2D63F`).
- Linux checks the [channel map](https://www.freedesktop.org/software/pulseaudio/doxygen/channelmap_8h.html) of an existing source and its monitor. The temporary **UnSynapsed 7.1** output remains eight channels.
- macOS accepts explicit speaker assignments and matching [Core Audio layout tags](https://developer.apple.com/documentation/coreaudiotypes/kaudiochannellayouttag_atmos_7_1_4). For BlackHole 16ch, assign all twelve speakers by name and leave four lanes unused. The stock and manual eight-channel maps retain their existing behavior.

Choose **Test 7.1.4** to hear twelve positions, then use **Speaker positions > Overhead** to set angles and individual levels. **Start** monitors your selected source. Check the live channel names and meters while a player sends decoded multichannel PCM. Test tones check the renderer only. They cannot confirm that your player sends height signals.

Stereo, 5.1 and 7.1 retain their available channels. If the height meters move on these tracks, check whether your player or operating system is expanding the signal. UnSynapsed does not decode object audio or create height channels from the horizontal mix.

## Tune the mix

Use **Speaker positions** to drag a speaker or select it and adjust the angle. **Speaker volume** adjusts one channel, including LFE. With playback stopped, use **Test this speaker** to hear that position alone. Turning off **Virtual 7.1 for headphones** keeps a stereo downmix. The local renderer uses [MIT KEMAR measurements](https://sound.media.mit.edu/resources/KEMAR.html) by Bill Gardner and Keith Martin.

**Audio Enhancement > Equalizer** has ten bands. Start with Flat, Music, Movie or Game. Editing a band creates a Custom curve. You can switch presets and come back to Custom. These changes affect the local mix and leave hardware EQ presets alone. **Reset to default** resets processing and speaker calibration while retaining your listening volume.

## Testing limits

The shared renderer has automated channel, level, timing, resampling and clipping tests. In an isolated Linux audio graph, VLC and Chrome played a local stereo, 5.1, 7.1 and stereo sequence with the same session running throughout. Tests used generated channel signals and simulated output hardware. They do not certify a streaming service, a physical headset or a particular Windows or macOS driver.
