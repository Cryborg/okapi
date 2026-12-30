//! Reads the trashes of the user, that of the home folder and those of the
//! mounted volumes, and prints how many entries they hold, of each sort and
//! by what is known of where they were, and how long it took: `cargo run
//! --release -p okapi-tools --features trash-bin --example trash_bin`. With
//! `--list`, also each entry. A development tool: it reads, it never restores
//! nor removes.
#![expect(
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "a development tool prints and fails by panicking"
)]

#[cfg(target_os = "linux")]
fn main() {
    use std::time::Instant;

    use okapi_tools::trash_bin::{Content, Origin, Places, read};

    let list = std::env::args().any(|argument| argument == "--list");
    let started = Instant::now();
    let report = read(&Places::of_the_session().unwrap()).unwrap();
    let elapsed = started.elapsed();
    let items = report.items();
    println!("{} entries in {elapsed:?}", items.len());
    let origins = |of: fn(&Origin) -> bool| items.iter().filter(|item| of(item.origin())).count();
    println!(
        "{:>8} restorable",
        origins(|origin| matches!(origin, Origin::Place(_)))
    );
    println!(
        "{:>8} from another disk",
        origins(|origin| matches!(origin, Origin::OtherDisk(_)))
    );
    println!(
        "{:>8} from an unknown place",
        origins(|origin| *origin == Origin::Unknown)
    );
    let contents = |of: fn(Content) -> bool| items.iter().filter(|item| of(item.content())).count();
    println!(
        "{:>8} files",
        contents(|content| matches!(content, Content::File { .. }))
    );
    println!(
        "{:>8} folders",
        contents(|content| content == Content::Folder)
    );
    println!("{:>8} links", contents(|content| content == Content::Link));
    println!(
        "{:>8} undated",
        items.iter().filter(|item| item.deleted().is_none()).count()
    );
    if list {
        for item in items {
            println!(
                "{:?} {:?} {:?}",
                item.deleted(),
                item.content(),
                item.origin()
            );
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("freedesktop's trashes are read on Linux only");
}
