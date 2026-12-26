//! Read-only IOKit transport. Each sensor thread owns its connection and
//! releases it when idle. No process-wide lock is held over a system call.
use super::*;
use std::{
    cell::RefCell,
    ffi::{c_char, c_void},
};

const READ: u8 = 5;
const KEY_AT: u8 = 8;
const INFO: u8 = 9;
const SELECTOR: u32 = 2;
const FLOAT: u32 = u32::from_be_bytes(*b"flt ");

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *const c_void;
    fn IOServiceGetMatchingService(port: u32, matching: *const c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connection: *mut u32) -> i32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connection: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

/// The controller's fixed 80-byte request and reply.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Message {
    key: u32,
    version: [u8; 8],
    limits: [u8; 16],
    size: u32,
    kind: u32,
    attributes: [u8; 4],
    result: u8,
    status: u8,
    command: u8,
    reserved: u8,
    index: u32,
    bytes: [u8; 32],
}
const _: () = assert!(size_of::<Message>() == 80);

struct Controller {
    connection: u32,
    keys: Option<Keys>,
}
impl Controller {
    fn open() -> Option<Self> {
        let mut connection = 0;
        // SAFETY: IOServiceGetMatchingService consumes the dictionary. The
        // service is released once and the connection is closed by Drop.
        unsafe {
            let matching = IOServiceMatching(c"AppleSMC".as_ptr());
            if matching.is_null() {
                return None;
            }
            let service = IOServiceGetMatchingService(0, matching);
            if service == 0 {
                return None;
            }
            let status = IOServiceOpen(
                service,
                mach2::traps::mach_task_self(),
                0,
                &raw mut connection,
            );
            IOObjectRelease(service);
            if status != 0 || connection == 0 {
                return None;
            }
        }
        Some(Self {
            connection,
            keys: None,
        })
    }
    fn discover(&self) -> Option<Keys> {
        let count = self.value(u32::from_be_bytes(*b"#KEY"), u32::from_be_bytes(*b"ui32"))?;
        discover(u32::from_be_bytes(count), |i| self.key_at(i))
    }
    fn call(&self, input: Message) -> Option<Message> {
        let mut output = Message::default();
        let mut size = size_of::<Message>();
        // SAFETY: Both buffers are live, initialized and exactly 80 bytes.
        let status = unsafe {
            IOConnectCallStructMethod(
                self.connection,
                SELECTOR,
                (&raw const input).cast(),
                size_of::<Message>(),
                (&raw mut output).cast(),
                &raw mut size,
            )
        };
        (status == 0 && output.result == 0 && size == size_of::<Message>()).then_some(output)
    }
    fn key_at(&self, index: u32) -> Option<u32> {
        let reply = self.call(Message {
            command: KEY_AT,
            index,
            ..Default::default()
        })?;
        Some(reply.key)
    }
    fn value(&self, key: u32, kind: u32) -> Option<[u8; 4]> {
        let info = self.call(Message {
            key,
            command: INFO,
            ..Default::default()
        })?;
        if info.size != 4 || info.kind != kind {
            return None;
        }
        let reply = self.call(Message {
            key,
            size: info.size,
            command: READ,
            ..Default::default()
        })?;
        Some(*reply.bytes.first_chunk()?)
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        // SAFETY: This is the only owner of the open connection.
        unsafe { IOServiceClose(self.connection) };
    }
}

pub(in super::super) fn sample(sensor: Sensor, display: bool) -> Temperatures {
    thread_local! {
        static CONTROLLER: RefCell<Option<Controller>> = const { RefCell::new(None) };
    }
    CONTROLLER.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = Controller::open();
        }
        let Some(controller) = slot.as_mut() else {
            return Temperatures::default();
        };
        // A failed scan leaves the GPU unavailable and is retried next time.
        // The independently named CPU aggregates can still be read safely.
        if (display || sensor.gpu()) && controller.keys.is_none() {
            controller.keys = controller.discover();
        }
        let empty = Keys::default();
        let keys = controller.keys.as_ref().unwrap_or(&empty);
        let result = keys.read(sensor, display, |key| {
            controller.value(key, FLOAT).map(f32::from_le_bytes)
        });
        if result == Temperatures::default() {
            *slot = None;
        }
        result
    })
}
