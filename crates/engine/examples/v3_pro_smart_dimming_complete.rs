//! Original Basilisk V3 Pro only; no background movement monitoring.
use anyhow::{Context, Result, ensure};
use std::{fs::OpenOptions, io, io::Write};
use unsynapsed_engine::{
    catalog::{PRODUCTS, onboard},
    link::Link,
    pairing::radio,
};
fn open(route: &str) -> Result<Link> {
    match route {
        "usb" => PRODUCTS[&0x00aa].open_controls(),
        "dock" => {
            let (probe, info) = radio::diagnostic(0x00ab, 0x00a4)?;
            println!("{info}");
            drop(probe);
            radio::controls(0x00ab, &radio::Routes::from([(0x00ab, 0x00a4)]))
        }
        _ => anyhow::bail!("Use usb or dock"),
    }
}
fn guard(l: &mut Link, route: &str, slot: u8) -> Result<()> {
    ensure!(
        matches!(
            (route, l.pid, l.io.paired_receiver()),
            ("usb", 0x00aa, None) | ("dock", 0x00ab, Some((0x00a4, _)))
        ),
        "Wrong route"
    );
    ensure!(
        (1..=5).contains(&slot) && onboard::active(l)? == slot,
        "Active profile changed"
    );
    Ok(())
}
fn read(l: &mut Link, route: &str, slot: u8) -> Result<Vec<u8>> {
    guard(l, route, slot)?;
    let v = l.request(0x1f, 7, 0x93, 3, &[slot])?;
    ensure!(
        v.len() == 3 && v[0] == slot && v[1] <= 1 && v[2] <= 2,
        "Invalid GET reply: {v:02X?}"
    );
    guard(l, route, slot)?;
    Ok(v)
}
fn write(l: &mut Link, route: &str, slot: u8, v: &[u8]) -> Result<()> {
    guard(l, route, slot)?;
    println!("SET 1F 07 13: {v:02X?}");
    let sent = l.request(0x1f, 7, 0x13, 3, v);
    let actual = read(l, route, slot)?;
    println!("GET 1F 07 93: {actual:02X?}");
    if actual.as_slice() != v {
        sent?;
        anyhow::bail!("Readback mismatch");
    }
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    ensure!(args.len() == 3, "Usage: <usb|dock> <read|test|restore>");
    let route = &args[1];
    let mode = &args[2];
    ensure!(
        matches!(mode.as_str(), "read" | "test" | "restore"),
        "Invalid mode"
    );
    let path = format!("smart-dimming-{route}-restore.txt");
    let mut l = open(route)?;
    let slot = onboard::active(&mut l)?;
    let original = read(&mut l, route, slot)?;
    println!(
        "Route: {route}; PID {:04X}; active slot {slot}; before GET: {original:02X?}",
        l.pid
    );
    if mode == "read" {
        return Ok(());
    }
    if mode == "restore" {
        let saved = std::fs::read_to_string(&path)?;
        let v: Vec<u8> = saved
            .split_whitespace()
            .map(|s| s.parse::<u8>())
            .collect::<std::result::Result<_, _>>()?;
        ensure!(
            v.len() == 3 && v[0] == slot && v[1] <= 1 && v[2] <= 2,
            "Invalid backup or wrong profile"
        );
        if original != v {
            write(&mut l, route, slot, &v)?;
        }
        ensure!(read(&mut l, route, slot)? == v, "Restore mismatch");
        std::fs::remove_file(&path)?;
        println!("RESTORE VERIFIED: {v:02X?}");
        return Ok(());
    }
    println!(
        "Close Synapse and UnSynapsed completely. Keep the same device/profile. Type YES to proceed."
    );
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    if line.trim() != "YES" {
        return Ok(());
    }
    ensure!(
        read(&mut l, route, slot)? == original,
        "Setting changed before test"
    );
    let mut backup = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .context("Existing recovery file: restore first")?;
    writeln!(backup, "{} {} {}", original[0], original[1], original[2])?;
    backup.sync_all()?;
    drop(backup);
    drop(l);
    let test = (|| -> Result<()> {
        let mut expected = original.clone();
        for (percent, raw) in [(0, 2), (25, 1), (50, 0)] {
            let mut l = open(route)?;
            ensure!(
                read(&mut l, route, slot)? == expected,
                "Unexpected external change"
            );
            let target = [slot, 1, raw];
            write(&mut l, route, slot, &target)?;
            expected = target.to_vec();
            drop(l);
            println!(
                "{percent}%: HID handle CLOSED. No polling or movement monitoring. Wait 10s, move mouse, then stop. Enter observation (or q to stop):"
            );
            let mut obs = String::new();
            let n = io::stdin().read_line(&mut obs)?;
            println!("Observation {percent}%: {}", obs.trim());
            let mut l = open(route)?;
            ensure!(
                read(&mut l, route, slot)? == expected,
                "Setting changed during observation"
            );
            drop(l);
            if n == 0 || obs.trim().eq_ignore_ascii_case("q") {
                break;
            }
        }
        Ok(())
    })();
    println!("Test result: {test:?}");
    let restore = (|| -> Result<()> {
        let mut l = open(route)?;
        if read(&mut l, route, slot)? != original {
            write(&mut l, route, slot, &original)?;
        }
        ensure!(read(&mut l, route, slot)? == original, "Restore mismatch");
        Ok(())
    })();
    if let Err(e) = restore {
        anyhow::bail!(
            "RESTORE NOT VERIFIED: {e:#}; keep {path} and run restore on same device/profile"
        );
    }
    std::fs::remove_file(&path)?;
    println!("RESTORE VERIFIED: {original:02X?}");
    test
}
