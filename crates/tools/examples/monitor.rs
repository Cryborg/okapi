//! Prints what the monitor reads of this machine, for the number of readings
//! given (two by default): `cargo run -p okapi-tools --features monitor
//! --example monitor`. A development tool: it only reads. Run under `time`,
//! it tells what the readings cost.
#![expect(
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "a development tool prints and fails by panicking"
)]

use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::Duration;

use okapi_rules::Language;
use okapi_tools::monitor::{ApplicationUse, Command, Sample, Sampler, Source};

const SPACE_TIMEOUT: Duration = Duration::from_secs(2);
const SHOWN: usize = 15;

fn main() {
    let readings: usize = std::env::args()
        .nth(1)
        .map_or(2, |count| count.parse().unwrap());
    let (sink, received) = mpsc::channel();
    let sampler = Sampler::start(sink, Language::French, SPACE_TIMEOUT).unwrap();
    sampler.send(Command::Watch(BTreeSet::from([
        Source::Memory,
        Source::Processor,
        Source::Processes,
        Source::Disks,
    ])));
    let mut disks = 0;
    // The disks are read last.
    while disks < readings {
        match received.recv().unwrap() {
            Sample::Processes(Ok(reading)) => {
                let mut applications = reading.applications;
                applications.sort_by(|first, second| used(second).total_cmp(&used(first)));
                println!("{} unreadable", reading.unreadable);
                for application in applications.iter().take(SHOWN) {
                    println!(
                        "{:>6.2} % {:>6} MB {:>3} {:?}",
                        used(application) * 100.0,
                        application.resident_bytes / 1_000_000,
                        application.processes.len(),
                        application.name,
                    );
                }
            }
            Sample::Disks(reading) => {
                println!("{reading:?}\n");
                disks += 1;
            }
            other => println!("{other:?}"),
        }
    }
}

fn used(application: &ApplicationUse) -> f64 {
    application.processor.unwrap_or(0.0)
}
