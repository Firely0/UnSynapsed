//! Observe the current login only while sharing. This does not depend on a
//! lighting sleep rule being enabled, acquire an inhibitor or unlock anything.
use super::{CLOSED, DESKTOP, Outcome};
use anyhow::{Result, ensure};
use futures_lite::StreamExt;
use std::{collections::HashMap, time::Duration};
use zbus::{
    Message, Proxy,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const SERVICE: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";

fn still_active(message: &Message) -> bool {
    let body = message.body();
    let Ok((_, changes, invalid)) =
        body.deserialize::<(&str, HashMap<String, OwnedValue>, Vec<&str>)>()
    else {
        return false;
    };
    for (name, expected) in [("LockedHint", false), ("Active", true)] {
        if invalid.contains(&name)
            || changes
                .get(name)
                .is_some_and(|v| bool::try_from(v).ok() != Some(expected))
        {
            return false;
        }
    }
    true
}

async fn monitor() -> Result<impl Future<Output = ()>> {
    ensure!(!crate::TEST_SUPPORT, "{DESKTOP}");
    ensure!(
        std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS")
            .is_none_or(|s| { s.to_str().is_some_and(super::portal::local_bus) }),
        "{DESKTOP}"
    );
    let bus = zbus::connection::Builder::system()?
        .method_timeout(Duration::from_secs(3))
        .build()
        .await?;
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
    let mut changes = properties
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
            && !manager.get_property::<bool>("PreparingForSleep").await?
            && !manager.get_property::<bool>("PreparingForShutdown").await?,
        "{DESKTOP}"
    );

    Ok(async move {
        loop {
            tokio::select! {
                _ = owner.next() => return,
                _ = removed.next() => return,
                _ = sleep.next() => return,
                _ = shutdown.next() => return,
                _ = lock.next() => return,
                event = changes.next() => if !event.as_ref().is_some_and(still_active) {
                    return;
                }
            }
        }
    })
}

pub(super) async fn while_unlocked(share: impl Future<Output = Outcome<()>>) -> Outcome<()> {
    let monitor = tokio::time::timeout(Duration::from_secs(5), monitor())
        .await
        .ok()
        .and_then(Result::ok)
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
            ("IdleHint", true, vec![], true),
            ("IdleHint", false, vec!["LockedHint"], false),
            ("IdleHint", false, vec!["Active"], false),
        ] {
            let changes = HashMap::from([(key, Value::from(value))]);
            let event = Message::signal(
                "/test",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
            )?
            .build(&(SESSION, changes, invalidated))?;
            assert_eq!(still_active(&event), active);
        }
        let malformed = Message::signal(
            "/test",
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
        )?
        .build(&())?;
        assert!(!still_active(&malformed));
        Ok(())
    }

    #[tokio::test]
    async fn a_pending_lock_wins_even_when_the_portal_is_ready() {
        let result = guarded(async {}, async { panic!("must not open the portal") }).await;
        assert_eq!(result, Err(CLOSED));
    }
}
