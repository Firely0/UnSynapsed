use super::*;

#[derive(Eq, PartialEq)]
pub(super) enum Event {
    Ready,
    Connected,
    Services,
    Discovered(String),
    Subscribed(String),
    Written(String),
    Data(String, Vec<u8>),
    Failure(&'static str),
}
pub(super) struct Bridge {
    tx: SyncSender<Event>,
    invalid: AtomicBool,
    lifetime: Lifetime,
    family: Option<Family>,
    startup: protocol30::StartupStatus,
}

define_class!(
    // SAFETY: NSObject has no extra subclass requirements. Only owned data
    // crosses the serial queue boundary, never Core Bluetooth references.
    #[unsafe(super=NSObject)]
    #[name = "UnSynapsedBleDelegate"]
    #[ivars = Bridge]
    pub(super) struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl CBCentralManagerDelegate for Delegate {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn state_changed(&self, manager: &CBCentralManager) {
            // SAFETY: Core Bluetooth supplies a non-null central here.
            let event = match unsafe { manager.state() } {
                CBManagerState::PoweredOn => Event::Ready,
                CBManagerState::Unauthorized => {
                    Event::Failure("Allow Bluetooth access in System Settings, then scan again.")
                }
                CBManagerState::PoweredOff => {
                    Event::Failure("Turn on Bluetooth in System Settings.")
                }
                CBManagerState::Unknown => return,
                CBManagerState::Resetting => {
                    self.ivars().lifetime.signal();
                    return;
                }
                _ => Event::Failure("Bluetooth is unavailable"),
            };
            if matches!(event, Event::Failure(_)) {
                self.ivars().lifetime.signal();
            }
            self.emit(event);
        }
        #[unsafe(method(centralManager:didConnectPeripheral:))]
        fn connected(&self, _c: &CBCentralManager, _p: &CBPeripheral) {
            self.emit(Event::Connected)
        }
        #[unsafe(method(centralManager:didFailToConnectPeripheral:error:))]
        fn failed(&self, _c: &CBCentralManager, _p: &CBPeripheral, _e: Option<&NSError>) {
            self.emit(Event::Failure(
                "Could not open the connected Bluetooth accessory",
            ))
        }
        #[unsafe(method(centralManager:didDisconnectPeripheral:error:))]
        fn lost(&self, _c: &CBCentralManager, _p: &CBPeripheral, _e: Option<&NSError>) {
            self.ivars().lifetime.signal();
            self.emit(Event::Failure("Bluetooth accessory disconnected"))
        }
    }
    unsafe impl CBPeripheralDelegate for Delegate {
        #[unsafe(method(peripheral:didDiscoverServices:))]
        fn services(&self, _p: &CBPeripheral, e: Option<&NSError>) {
            self.finish(e, Event::Services)
        }
        #[unsafe(method(peripheral:didModifyServices:))]
        fn changed(&self, _p: &CBPeripheral, _s: &NSArray<CBService>) {
            self.ivars().lifetime.signal();
            self.emit(Event::Failure("Bluetooth service changed. Scan again."))
        }
        #[unsafe(method(peripheral:didDiscoverCharacteristicsForService:error:))]
        fn discovered(&self, _p: &CBPeripheral, svc: &CBService, e: Option<&NSError>) {
            // SAFETY: The service is retained for the duration of this callback.
            self.finish(e, Event::Discovered(unsafe { identifier(&svc.UUID()) }))
        }
        #[unsafe(method(peripheral:didUpdateNotificationStateForCharacteristic:error:))]
        fn subscribed(&self, _p: &CBPeripheral, c: &CBCharacteristic, e: Option<&NSError>) {
            // SAFETY: Core Bluetooth retains the characteristic throughout
            // the state callback, including a lost subscription.
            if e.is_some() || !unsafe { c.isNotifying() } {
                self.ivars().lifetime.signal();
            }
            self.finish(e, Event::Subscribed(key(c)))
        }
        #[unsafe(method(peripheral:didWriteValueForCharacteristic:error:))]
        fn written(&self, _p: &CBPeripheral, c: &CBCharacteristic, e: Option<&NSError>) {
            self.finish(e, Event::Written(key(c)))
        }
        #[unsafe(method(peripheral:didUpdateValueForCharacteristic:error:))]
        fn data(&self, _p: &CBPeripheral, c: &CBCharacteristic, e: Option<&NSError>) {
            // SAFETY: copy the immutable value while the callback owns it.
            if e.is_none()
                && let Some(bytes) = unsafe { c.value() }
                && (1..=512).contains(&bytes.len())
            {
                let value = bytes.to_vec();
                if self
                    .ivars()
                    .family
                    .is_some_and(|f| is_headset_event(f, &value))
                {
                    return;
                }
                let source = key(c);
                if self.ivars().family == Some(Family::Rz30)
                    && source == expected(Family::Rz30.ids()[2])
                    && self.ivars().startup.consume(&value)
                {
                    return;
                }
                self.emit(Event::Data(source, value));
            } else {
                self.emit(Event::Failure(
                    "Could not read this Bluetooth characteristic",
                ));
            }
        }
    }
);
fn key(c: &CBCharacteristic) -> String {
    // SAFETY: only called with a characteristic provided by Core Bluetooth.
    unsafe { identifier(&c.UUID()) }
}
impl Delegate {
    pub(super) fn new_listener(family: Option<Family>) -> (Retained<Self>, Receiver<Event>) {
        let (tx, rx) = mpsc::sync_channel(16);
        let obj = Self::alloc().set_ivars(Bridge {
            tx,
            invalid: AtomicBool::new(false),
            lifetime: Lifetime::default(),
            family,
            startup: Default::default(),
        });
        // SAFETY: all ivars initialized, standard NSObject init.
        (unsafe { msg_send![super(obj), init] }, rx)
    }
    pub(super) fn subscribing(&self, pid: u16) {
        self.ivars().startup.subscribe(pid);
    }
    pub(super) fn lifetime(&self) -> &Lifetime {
        &self.ivars().lifetime
    }
    pub(super) fn valid(&self) -> Result<()> {
        ensure!(
            !self.ivars().invalid.load(Ordering::Acquire),
            "Bluetooth notification queue overflow. Scan again."
        );
        Ok(())
    }
    fn emit(&self, event: Event) {
        if self.ivars().tx.try_send(event).is_err() {
            self.ivars().invalid.store(true, Ordering::Release);
        }
    }
    fn finish(&self, error: Option<&NSError>, event: Event) {
        self.emit(if error.is_some() {
            Event::Failure("The Bluetooth accessory rejected this operation")
        } else {
            event
        })
    }
}
