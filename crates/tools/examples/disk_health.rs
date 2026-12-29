//! Prints what the disks of this machine say of their health, as the disk
//! health screen would show it: `cargo run -p okapi-tools --features
//! disk-health --example disk_health`. A development tool: it only reads.
#![expect(
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "a development tool prints and fails by panicking"
)]

#[cfg(target_os = "linux")]
fn main() {
    for disk in okapi_tools::disk_health::read().unwrap() {
        println!("{disk:#?}");
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
