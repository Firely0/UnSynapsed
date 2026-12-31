# Receive Chroma Link colors in a local bridge

Use this optional interface when your own companion already controls a lighting system. The desktop sends up to five colors to one manually paired companion on the same computer. The companion owns its lights, permissions and recovery. This interface does not authorize access to a controller or provide a vendor driver.

## Try five simulated lamps

The [example](demo.py) uses five in-memory lamps and a private interactive terminal. It needs Python 3.10 or newer and the [receiver](partner.py) next to it. There are no packages to install.

1. Follow [the desktop instructions](../../docs/game-lighting.md#link-a-local-lighting-bridge). Note the temporary port.
2. From the project root, run `python integrations/lighting/demo.py`. Enter that port. Type the eight digits displayed by the demo into UnSynapsed. Keep the code private.
3. In UnSynapsed, check **Five lamp demo** and choose a Chroma Link channel for each simulated lamp. Try assigning channel 1 to Desk, 2 to Left, 3 to Right and leaving Top and Rear off. Approve in the desktop.
4. Check the same choices in the terminal before typing `yes`. Decline if either side is unfamiliar. The host waits for both approvals.
5. Use a game that sends Chroma Link colors or test a Chroma Link clip from the animation editor. Watch the RGB hex values. Pausing the bridge restores the selected lamps to their original gray. Resume and stop the bridge to check a second restoration.

For unit tests without a desktop or sockets, run `python -B integrations/lighting/test_partner.py`. The host tests in `tools/check-chroma.py` also run a noninteractive simulation on private loopback ports.

## Build a receiver

The helper connects once to the **numeric IPv4 loopback** address and the port you supply. The caller implements `partner.Receiver`. This example uses the same memory-backed receiver as the demo.

```python
from demo import Lamps
import partner

class Desk(Lamps):
    def pair(self, code):
        # Display only in this companion's private pairing UI.
        window.show_code(code)

    def approve(self, channels):
        # Poll for an explicit user decision on this exact mapping.
        # Never block on a dialog or accept on the basis of a name.
        return window.confirmed(channels)

# Call on a worker after the user starts pairing and provides a port.
partner.run(port, "Desk lights", ("Left", "Right", "Top", "Rear", "Desk"), 10, Desk())
```

Replace `window` with your own display and confirmation UI. Replace the simulated lamps only after verifying the controller protocol and the exact control route. The three output callbacks are synchronous. Keep each one comfortably below a second.

| Callback | What your companion must check |
| --- | --- |
| `frame(rgb)` | The approved outputs still match the original connection and are enabled. Before the first change, confirm exclusive control and read the baseline. For subsequent frames check the last applied values first. Apply and verify only the selected zones. Each entry is an RGB tuple or `None` for an excluded zone. |
| `verify()` | The same owner still controls the same outputs and the last frame is intact. No repaint is needed. |
| `restore()` | Check ownership and the last state. Restore and verify the original values on the same outputs, then release them. The next frame starts with a fresh baseline and the same approved connection. |

Stop on a changed route, loss of ownership, unknown readback or timeout. Never overwrite an external change. Handle any safe local recovery **before** raising `partner.Conflict` for a detected change or `partner.Unknown` for uncertain state. The helper reports the failure and does not retry. Give the operator a manual recovery path. A transport with no reliable way to verify ownership and recovery is unsuitable for this protocol.

Enforce a local two-second watchdog independent of the network thread and any potentially blocking hardware callback. On timeout, desktop loss, sleep, EOF, malformed input, cancellation or connection failure, expire the grant and restore only while safe. If the companion itself crashes, use the controller's own fail-safe or explain the recovery procedure. Never restart a session automatically.

## Which lights can a companion control?

Use a controller that can identify the same lights throughout the session, reserve them for one owner, confirm changes and restore their prior state. A successful socket write alone cannot establish that a lamp changed color. The built-in [game lighting outputs](../../docs/game-lighting.md) work independently of this interface.

Two examples explain why a companion needs to check the specific control mode before offering a light.

- [Nanoleaf Light Panels](https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2789310530/Nanoleaf+Light+Panels+Open+API+Documentation) accept an HTTP request to enter external control and then receive UDP frames at up to 10 Hz. The documented stream has no receipt for each frame. Entering external control also does not establish that the companion still owns the panels.
- [Yeelight's LAN protocol](https://www.yeelight.com/download/Yeelight_Inter-Operation_Spec.pdf) limits a normal connection to 60 commands per minute. Music mode removes that limit and stops property reports. A companion relying on those reports would lose its way to verify the last color and detect another owner's change.

UnSynapsed does not scan for or enroll either system. Leave any route that cannot verify control out of the offer.

## Wire version 1

Use one TCP connection to `127.0.0.1` on the port displayed in Settings. Only start it after the user acts. The application has to be open and game lighting enabled. HTTP clients, WebSocket clients and browser origins cannot enroll through the game service. Any native program on the same computer can attempt a connection while pairing is open. The title and capabilities are self-reported. The pairing code ties the user's approval to this connection. It does not authenticate the identity of the program. Keep port entry, pairing and mapping review on both sides under direct user control.

Each line is ASCII with a final LF, at most 1,024 bytes including the LF. The companion sends this initial line, including the `USL1 ` prefix.

```text
USL1 {"bridge":"Desk lights","zones":["Left","Right","Rear"],"rate":10,"exclusive":true,"restore":true}
```

- Use 1–5 distinct zone names, ignoring ASCII case. Every label has 1–32 ASCII letters, digits, spaces, underscores or hyphens. Begin with a letter or digit and omit trailing spaces. Use generic labels. Never send credentials, identifiers, paths or device addresses.
- `rate` is the maximum number of new frames per second, an integer from 1 to 30. Both flags must be true. Enroll only if your integration can actually enforce these requirements.
- All subsequent lines are JSON objects without a prefix. Every host message contains `seq` and `op`. The first sequence number is 1. Each subsequent message increments it by one. Reply once within one second, echoing the sequence number with `ack`. Send only the documented fields. No batching, retries or unsolicited updates.

| Host message | Reply |
| --- | --- |
| `{"seq":1,"op":"pair","code":"01234567","channels":5,"lease_ms":2000}` | `{"seq":1,"ack":"waiting"}`. Display the code privately, preserving leading zeroes. |
| `{"seq":2,"op":"wait"}` | `{"seq":2,"ack":"waiting"}`. Do nothing to the lights. |
| `{"seq":3,"op":"review","channels":[2,1,0],"rate":10}` | `waiting` while the user checks the mapping in the companion. Reply `ready` after explicit confirmation. |
| `{"seq":4,"op":"idle"}` | `idle`. No lamps are claimed. |
| `{"seq":5,"op":"frame","rgb":[[255,0,0],[0,128,0],null]}` | `applied` after successful verification. |
| `{"seq":6,"op":"hold"}` | `owned` after checking the prior frame. |
| `{"seq":7,"op":"restore"}` | `restored` after successful restoration and release. |
| `{"seq":8,"op":"end"}` | `ended`. Close the connection. |

The mapping has one entry per zone in registration order. Values 1–5 select Chroma Link channels. Zero means excluded and must always receive `null`. At least one channel must be selected. Two zones can use the same channel. RGB components are integers from 0 to 255. Black is a color.

`wait`, `review`, `idle` and `hold` may repeat with new sequence numbers. The host waits a full frame interval after an `applied` reply before the next frame. It sends `restore` before returning to idle after an active frame, including on pause or loss of game colors. A terminal `conflict` or `unknown` reply ends the connection without replay. If the connection breaks, the desktop cannot confirm recovery. Always obey the independent watchdog.

The only shared game data is the selected Chroma Link output after application priority and exclusions. It can include an approved browser game's colors, local clients and a user's test animation. The stream has no device handles, input events, game titles or access to the separate [local automation API](../../docs/local-api.md).
