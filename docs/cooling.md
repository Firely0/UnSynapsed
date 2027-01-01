# Cooling dashboard

Open **Performance** on the Laptop Cooling Pad, PWM PC Fan Controller or Hanbo AIO 240 mm. On the Core X V2, open **Customize**. The chart shows host CPU and GPU temperatures over the last two minutes. Select **°C** or **°F** once to use that unit across the cooling pages for this session. Fan limits and the values sent to controllers stay the same.

## Reading the chart

Each row shows its sensor source, the age of the last valid sample, the current reading and the highest recent value. Peak values can come from different times. A dash means a current reading is missing or stale. A gap in the chart breaks the line. A change of sensor starts a fresh history for that sensor.

The app requests readings every two seconds while a connected cooling page is visible. If the desktop cannot report visibility, the page must have focus. The optional [Mac menu bar display](guide.md#macos-temperatures) shares this reader. History stays in memory. A confirmed fan curve uses its own fresh measurements. Displaying a chart never starts a fan session.

| Source | What it reports |
| --- | --- |
| Windows CPU | An already running [LibreHardwareMonitor WMI provider](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.4/LibreHardwareMonitor/WMI/Sensor.cs) supplies package temperature. Load, highest core clock and package watts require a matching CPU identifier. |
| Windows GPU | The [Windows display driver](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata) must identify one NVIDIA adapter with a single physical GPU. Memory clock and relative power in percent depend on that driver. |
| Linux | Supported `hwmon` sources include `coretemp`, `k10temp`, `nvidia` and `nouveau`. Without an NVIDIA source, a single [AMDGPU provider](https://docs.kernel.org/gpu/amdgpu/thermal.html) can supply display-only readings including utilization, clocks and SoC power. SoC power can include the CPU. GPU fan curves still need one supported NVIDIA source. |
| Apple silicon | CPU and GPU temperatures use available Apple SMC readings. Display-only fallbacks cannot drive fan curves. |

## Checking the controller

- The pad reports a target. It cannot confirm how fast the fan is spinning. If firmware and software targets appear together, their presence does not establish ownership.
- Core X V2 can follow **GPU** or **Chassis**. The host GPU may be outside this enclosure. Choose **Chassis** for the enclosure’s own sensor. The fan setting is a target.
- PWM duty is a percentage. A separate tachometer reading shows measured RPM when available.
- Hanbo pump curves use coolant temperature. Advanced radiator fan curves use fresh CPU readings. Select **Read controls** to refresh the coolant temperature and measured pump and fan speeds. The host chart is independent of these readings.

On a Blade with custom curves, click the graph to add a point or drag an existing point. Right-click a point to remove it. Keep at least two points. Changing the display between RPM and percent leaves the curve intact. Review and confirm changes when prompted.

If a fan update stops partway through, refresh the fan settings and check both fans before retrying. A reported change on one fan only confirms that fan.

For a supported Blade and powered cooling pad, see [HyperBoost](hyperboost.md).

## Cycling pad modes from a Blade

On a Blade 16 with USB controller `029F`, `02B7`, `02C6` or `02E0`, you can choose a global keyboard shortcut for one Laptop Cooling Pad (`0F43`). Leave other fan controllers closed.

1. Connect the pad directly over USB and connect its power supply. Turn on the pad. Select **Quiet**, **Balanced** or **Performance** in the pad’s **Performance** tab.
2. Open **App Shortcuts → Global shortcuts**. Review the three fixed speeds from the current pad profile. Choose **Check and enable pad shortcuts**. This reads both devices and enables any saved pad shortcut for this connection.
3. Choose **Add shortcut**, select an unused combination the desktop recognizes and choose **Next cooling pad mode** for your Blade. Save it and leave UnSynapsed running. If the last check is older than 30 seconds, choose **Refresh** to edit the shortcut.
4. Press once per step. The [pad controller](https://apps.razer.com/synapse/products/3907/mw/6259.1529b31132d0cecf69ed.js) cycles through **Low → Medium → High → Quiet → Balanced → Performance** and returns to Low. The fixed speeds default to 1,600 / 2,200 / 2,700 RPM when no pad profile is saved. Pausing the shortcut leaves the last setting in effect.

The shortcut leaves both pad buttons and the Blade’s Fn row alone. It never starts HyperBoost. On each press the app verifies the same USB devices, external power, fan power, current setting, laptop fan modes and accessory list. An active pad curve, a HyperBoost session or conflicting fan targets block the step. If power, the controller or fixed speeds change, start again from a known pad preset. Recheck after restarting UnSynapsed or reconnecting either device.
