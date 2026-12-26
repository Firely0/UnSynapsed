//! Read-only discovery for additional keyboard connections. No mode changes,
//! LED writes, keyboard event monitoring, hooks or profile writes.
#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use unsynapsed_engine::catalog::{PRODUCTS, gaming::hybrid};

    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [list] if list == "--list" => {
            for (&pid, product) in PRODUCTS.iter() {
                let status = hybrid::eligibility(pid);
                if status != hybrid::Eligibility::Unsupported {
                    println!(
                        "{pid:04X}  {:?}  {} ({})",
                        status, product.name, product.variant
                    );
                }
            }
        }
        [flag, raw] if flag == "--pid" => {
            let pid =
                u16::from_str_radix(raw.trim_start_matches("0x").trim_start_matches("0X"), 16)
                    .context("Expected a hexadecimal connection PID")?;
            ensure!(
                hybrid::can_read_probe(pid),
                "Not a Hybrid probe route; use --list"
            );
            let probe = hybrid::read_probe(pid)?;
            println!("PID={pid:04X} status={:?}", hybrid::eligibility(pid));
            println!("Slot={:?} mode_tx={:02X}", probe.slot, probe.mode_tx);
            println!("Device mode reply={:02X?}", probe.mode_reply);
            println!("Live Gaming Mode={}", probe.gaming_active);
            println!("Read-only result; this does not authorize a mode change.");
        }
        _ => anyhow::bail!("Close Synapse and UnSynapsed first. Use --list or --pid HEX."),
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Hybrid read-only probe is Windows-only");
}
