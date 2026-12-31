//! A cached BluetoothLEDevice can already be connected again by the next
//! worker poll. Keep both event handlers for the whole notification stream.
//! A transition invalidates that particular stream, even on the same path.
use super::*;
use windows::core::IInspectable;

pub(super) struct Watch {
    device: BluetoothLEDevice,
    status: i64,
    services: Option<i64>,
    lost: Lifetime,
}

impl Watch {
    pub(super) fn lifetime(&self) -> Lifetime {
        self.lost.clone()
    }

    pub(super) fn new(
        device: BluetoothLEDevice,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let lost = Lifetime::default();
        let changed = lost.clone();
        let handler = TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |_, _| {
            // Do not query the device from its callback. A rapid disconnect
            // and reconnect can deliver both events after it is connected.
            changed.signal();
            wake();
            Ok(())
        });
        let status = device.ConnectionStatusChanged(&handler)?;
        let mut watch = Self {
            device,
            status,
            services: None,
            lost,
        };
        watch.services = Some(watch.device.GattServicesChanged(&handler)?);
        ensure!(watch.current(), "Bluetooth disconnected");
        Ok(watch)
    }

    pub(super) fn current(&self) -> bool {
        self.lost.current(
            self.device
                .ConnectionStatus()
                .is_ok_and(|s| s == BluetoothConnectionStatus::Connected),
        )
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(token) = self.services {
            let _ = self.device.RemoveGattServicesChanged(token);
        }
        let _ = self.device.RemoveConnectionStatusChanged(self.status);
    }
}
