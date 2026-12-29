//! Prints how this machine stands towards the network, as the protection
//! screen would show it: `cargo run -p okapi-tools --features protection
//! --example protection`. A development tool: it only reads.
#![expect(
    clippy::print_stdout,
    reason = "a development tool prints what it read"
)]

#[cfg(target_os = "linux")]
fn main() {
    use okapi_tools::protection::{SystemSources, read};
    println!("{:#?}", read(&SystemSources(okapi_rules::Language::French)));
}

#[cfg(not(target_os = "linux"))]
fn main() {}
