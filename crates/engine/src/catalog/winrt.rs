//! Keep a WinRT apartment on its owner thread and bound asynchronous work.
use anyhow::{Result, bail};
use std::{sync::mpsc, time::Duration};
use windows::{
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::RuntimeType,
};
use windows_future::IAsyncOperation;

pub(super) fn wait<T: RuntimeType + Send + 'static>(op: IAsyncOperation<T>) -> Result<T> {
    wait_for(op, Duration::from_secs(3))
}

pub(super) fn wait_for<T: RuntimeType + Send + 'static>(
    op: IAsyncOperation<T>,
    timeout: Duration,
) -> Result<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    op.when(move |r| {
        let _ = tx.try_send(r);
    })?;
    match rx.recv_timeout(timeout) {
        Ok(result) => Ok(result?),
        Err(_) => {
            let _ = op.Cancel();
            bail!("Windows operation timed out")
        }
    }
}

pub(crate) struct Runtime(std::marker::PhantomData<std::rc::Rc<()>>);
impl Runtime {
    pub(crate) fn enter() -> Result<Self> {
        // SAFETY: this guard must stay on the thread that entered the apartment.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balances the successful RoInitialize on the worker.
        unsafe { RoUninitialize() }
    }
}
