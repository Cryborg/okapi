//! Prints the programs started with this session, then the services started
//! with the computer, as the Startup screen would show them: `cargo run -p okapi-tools --features startup --example
//! startup`. A development tool: it reads, it never writes.
#![expect(
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "a development tool prints and fails by panicking"
)]

fn main() {
    let places = okapi_tools::startup::Places::session(okapi_rules::Language::of_session(|name| {
        std::env::var_os(name)
    }))
    .unwrap();
    println!("{places:#?}");
    for entry in okapi_tools::startup::list(&places).unwrap() {
        println!(
            "{} {:?} {} | {} | {:?} | editable: {}",
            if entry.enabled { "on " } else { "off" },
            entry.kind,
            entry.title,
            entry.description,
            entry.name,
            entry.editable,
        );
    }
    for service in okapi_tools::startup::services::list(&places.services).unwrap() {
        println!("{service:?}");
    }
}
