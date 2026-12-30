//! Prints the old kernels and the packages no longer needed of this machine,
//! as the screen would offer them, to compare with `apt-get -s autoremove`:
//! `cargo run -p okapi-tools --features apps --example unneeded`. A copy of
//! apt's `extended_states` given as an argument is read instead of the
//! system's. A development tool: it only reads.
#![expect(
    clippy::print_stdout,
    reason = "a development tool prints what it read"
)]

#[cfg(target_os = "linux")]
fn main() {
    use okapi_tools::apps::{DebPlaces, debs};

    // The roots by reason and the time taken are in the traces.
    tracing_subscriber::fmt().init();
    let mut places = DebPlaces::system();
    if let Some(extended_states) = std::env::args_os().nth(1) {
        places.extended_states = extended_states.into();
    }
    let read = match debs::read(&places) {
        Ok(read) => read,
        Err(unread) => return println!("nothing told: {unread:?}"),
    };
    for kernel in &read.kernels.kept {
        println!("kept kernel {}: {:?}", kernel.shown, kernel.reason);
    }
    for kernel in &read.kernels.offered {
        println!("OLD KERNEL {} ({} bytes)", kernel.version, kernel.bytes);
        for package in &kernel.packages {
            println!("    {} {}", package.name, package.version);
        }
    }
    for orphan in &read.orphans {
        let bytes = orphan.bytes.unwrap_or_default();
        println!("UNNEEDED {} ({bytes} bytes)", orphan.id.name);
    }
    println!("space of /boot: {:?}", read.boot);
}

#[cfg(not(target_os = "linux"))]
fn main() {}
