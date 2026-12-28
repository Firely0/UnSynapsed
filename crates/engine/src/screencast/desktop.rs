//! Observe the current login only while sharing. This does not depend on a
//! lighting sleep rule being enabled, acquire an inhibitor or unlock anything.
use super::{CLOSED, DESKTOP, Outcome};
use anyhow::{Result, ensure};
use futures_lite::{Stream, StreamExt};
use std::{collections::HashMap, time::Duration};
use zbus::{
    Message, Proxy,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const SERVICE: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";

fn still_active(message: &Message, stop_on_idle: bool) -> bool {
    let body = message.body();
    let Ok((SESSION, changes, invalid)) =
        body.deserialize::<(&str, HashMap<String, OwnedValue>, Vec<&str>)>()
    else {
        return false;
    };
    let allows = |name: &str, expected: bool| {
        !invalid.contains(&name)
            && changes
                .get(name)
                .is_none_or(|v| bool::try_from(v).ok() == Some(expected))
    };
    allows("LockedHint", false)
        && allows("Active", true)
        && (!stop_on_idle || allows("IdleHint", false))
}

// X11 also has native blanking and DPMS signals on desktops without a
// login manager. Never try to activate a service just to detect a lock.
pub(crate) async fn monitor(
    stop_on_idle: bool,
    x11: bool,
) -> Result<Option<impl Future<Output = ()>>> {
    ensure!(!crate::TEST_SUPPORT, "{DESKTOP}");
    let builder = match std::env::var("DBUS_SYSTEM_BUS_ADDRESS") {
        Ok(address) if super::portal::local_bus(&address) => {
            zbus::connection::Builder::address(address.as_str())?
        }
        Err(std::env::VarError::NotPresent) => {
            if x11 && !std::path::Path::new("/run/dbus/system_bus_socket").try_exists()? {
                return Ok(None);
            }
            zbus::connection::Builder::system()?
        }
        _ => anyhow::bail!("{DESKTOP}"),
    };
    let bus = builder
        .method_timeout(Duration::from_secs(3))
        .build()
        .await?;
    if x11
        && !zbus::fdo::DBusProxy::new(&bus)
            .await?
            .name_has_owner(SERVICE.try_into()?)
            .await?
    {
        return Ok(None);
    }
    let manager = Proxy::new(
        &bus,
        SERVICE,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut owner = manager.receive_owner_changed().await?;
    let mut sleep = manager.receive_signal("PrepareForSleep").await?;
    let mut shutdown = manager.receive_signal("PrepareForShutdown").await?;
    // Resolve the real path for signals, including apps launched by the user
    // service manager, which may have no login session of their own.
    let path: OwnedObjectPath = manager.call("GetSession", &("auto",)).await?;
    let session = Proxy::new(&bus, SERVICE, path.clone(), SESSION).await?;
    let properties = Proxy::new(&bus, SERVICE, path, "org.freedesktop.DBus.Properties").await?;
    let mut lock = session.receive_signal("Lock").await?;
    let changes = properties
        .receive_signal_with_args("PropertiesChanged", &[(0, SESSION)])
        .await?;
    let id = session.get_property::<String>("Id").await?;
    let mut removed = manager
        .receive_signal_with_args("SessionRemoved", &[(0, &id)])
        .await?;

    // Subscribe before reading the initial snapshot so no transition is lost.
    ensure!(
        session.get_property::<bool>("Active").await?
            && !session.get_property::<bool>("LockedHint").await?
            && (!stop_on_idle || !session.get_property::<bool>("IdleHint").await?)
            && !manager.get_property::<bool>("PreparingForSleep").await?
            && !manager.get_property::<bool>("PreparingForShutdown").await?,
        "{DESKTOP}"
    );

    let stop = async move {
        tokio::select! {
            _ = owner.next() => (),
            _ = removed.next() => (),
            _ = sleep.next() => (),
            _ = shutdown.next() => (),
            _ = lock.next() => (),
        }
    };
    Ok(Some(watch(stop, changes, stop_on_idle)))
}

async fn watch(
    stop: impl Future<Output = ()>,
    mut changes: impl Stream<Item = Message> + Unpin,
    stop_on_idle: bool,
) {
    tokio::pin!(stop);
    loop {
        for _ in 0..super::SIGNAL_BATCH {
            tokio::select! {
                biased;
                _ = &mut stop => return,
                event = changes.next() => if !event.as_ref().is_some_and(|event| still_active(event, stop_on_idle)) {
                    return;
                }
            }
        }
        tokio::task::yield_now().await;
    }
}

pub(super) async fn while_unlocked(
    stop_on_idle: bool,
    share: impl Future<Output = Outcome<()>>,
) -> Outcome<()> {
    let monitor = tokio::time::timeout(Duration::from_secs(5), monitor(stop_on_idle, false))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .ok_or(DESKTOP)?;
    guarded(monitor, share).await
}

async fn guarded(
    stop: impl Future<Output = ()>,
    share: impl Future<Output = Outcome<()>>,
) -> Outcome<()> {
    tokio::select! {
        biased;
        () = stop => Err(CLOSED),
        outcome = share => outcome,
    }
}

mod x11;
pub(crate) use x11::X11Session;

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn lock_inactive_unknown_and_invalidated_state_end_sharing() -> Result<()> {
        for (key, value, invalidated, active) in [
            ("LockedHint", true, vec![], false),
            ("LockedHint", false, vec![], true),
            ("Active", false, vec![], false),
            ("Active", true, vec![], true),
            ("IdleHint", true, vec![], false),
            ("IdleHint", false, vec![], true),
            ("Active", true, vec!["IdleHint"], false),
            ("IdleHint", false, vec!["LockedHint"], false),
            ("IdleHint", false, vec!["Active"], false),
        ] {
            let changes = HashMap::from([(key, Value::from(value))]);
            let event = Message::signal(
                "/test",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
            )?
            .build(&(SESSION, changes, &invalidated))?;
            assert_eq!(still_active(&event, true), active);
            let only_idle = key == "IdleHint" && value || invalidated == ["IdleHint"];
            assert_eq!(still_active(&event, false), active || only_idle);
        }
        let malformed = Message::signal(
            "/test",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
        )?
        .build(&())?;
        assert!(!still_active(&malformed, true));
        assert!(!still_active(&malformed, false));
        for (interface, key, value) in [
            (SESSION, "Active", Value::from(1u32)),
            (SESSION, "LockedHint", Value::from("false")),
            (SESSION, "IdleHint", Value::from("false")),
            ("unrelated", "LockedHint", Value::from(false)),
        ] {
            let event = Message::signal(
                "/test",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
            )?
            .build(&(interface, HashMap::from([(key, value)]), Vec::<&str>::new()))?;
            assert!(!still_active(&event, true));
        }
        Ok(())
    }

    #[tokio::test]
    async fn explicit_idle_opt_out_never_overrides_a_lock() -> Result<()> {
        use futures_lite::{StreamExt, future::poll_once, stream};
        let event = |name| {
            Message::signal(
                "/test",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
            )?
            .build(&(
                SESSION,
                HashMap::from([(name, Value::from(true))]),
                Vec::<&str>::new(),
            ))
        };
        for (key, guard, stopped) in [
            ("IdleHint", true, true),
            ("IdleHint", false, false),
            ("LockedHint", true, true),
            ("LockedHint", false, true),
        ] {
            let events = stream::once(event(key)?).chain(stream::pending());
            let stop = watch(std::future::pending(), events, guard);
            assert_eq!(poll_once(stop).await.is_some(), stopped);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_pending_lock_wins_even_when_the_portal_is_ready() {
        let result = guarded(async {}, async { panic!("must not open the portal") }).await;
        assert_eq!(result, Err(CLOSED));
    }

    #[tokio::test]
    async fn busy_properties_cannot_starve_lock_or_explicit_stop() -> Result<()> {
        use futures_lite::{future::poll_once, stream};
        let active = Message::signal(
            "/test",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
        )?
        .build(&(
            SESSION,
            HashMap::from([("Active", Value::from(true))]),
            Vec::<&str>::new(),
        ))?;
        let events = stream::iter((0..256).map(|_| active.clone()));
        assert!(
            poll_once(watch(std::future::pending(), events, true))
                .await
                .is_none()
        );
        let (lock, locked) = tokio::sync::oneshot::channel::<()>();
        let mut lock = Some(lock);
        let mut received = 0;
        let events = stream::iter((0..256).map(|_| {
            received += 1;
            drop(lock.take());
            active.clone()
        }));
        watch(
            async {
                let _ = locked.await;
            },
            events,
            true,
        )
        .await;
        assert_eq!(received, 1);
        Ok(())
    }

    #[tokio::test]
    async fn locking_drops_a_pending_prompt_or_live_share_without_restarting() {
        use std::cell::Cell;
        let openings = Cell::new(0);
        let (lock, locked) = tokio::sync::oneshot::channel();
        let (active, ended) = tokio::sync::oneshot::channel::<()>();
        let share = async {
            let _session = active;
            openings.set(openings.get() + 1);
            lock.send(()).unwrap();
            std::future::pending().await
        };
        assert_eq!(
            guarded(async { locked.await.unwrap() }, share).await,
            Err(CLOSED)
        );
        assert!(ended.await.is_err());
        assert_eq!(openings.get(), 1);
    }
}
