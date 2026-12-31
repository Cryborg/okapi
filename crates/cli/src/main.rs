//! Okapi command line interface: scans what the cleaning rules can remove,
//! and with `--clean` removes the preselected groups, in the same process
//! (identifiers never outlive the report that gave them, invariant 1).
//! `okapi automatic` is the cleaning nobody watches ([`automatic`]).

mod args;
mod automatic;
mod exit;
mod interrupt;
mod output;
mod selection;
mod text;

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Instant, SystemTime};

use okapi_engine::{
    Category, CleanOutcome, CleanReceipt, CustomFolder, DEFAULT_MIN_AGE, Exclusions, ItemId,
    ScanIssue, ScanOptions, ScanReport, Stop, clean_watched, scan_watched, settings_min_age,
};
use okapi_rules::{
    Language, Os, RuleSet, SESSION_VARIABLES, THIRD_PARTY_NOTICES, TemplateVariables,
};
use okapi_store::{History, HistoryUnavailable, Opened, Settings, StoreError, journal};

use crate::args::{Command, Run, Verbosity};
use crate::automatic::{Agreement, Refusal};
use crate::interrupt::Interrupt;
use crate::output::{Output, Shown, error_line, summaries};
use crate::selection::Decision;
use crate::text::{Message, text};

/// Okapi's own license, shown by `okapi licenses`.
const LICENSE: &str = include_str!("../../../LICENSE");
/// The licenses of the crates built into this binary (`cargo about`).
const CRATES_NOTICES: &str = include_str!("../CRATES_NOTICES");

fn main() -> ExitCode {
    let session = Language::of_session(|name| env::var_os(name));
    // Settings that cannot be read leave the session's: an analysis says
    // why in it (`load_settings`).
    let language = Settings::language(okapi_platform::config_directory().as_deref(), session);
    let say = |message: &Message<'_>| text(language, message);
    let mut output = Output::new();
    let run = match args::parse(env::args_os().skip(1)) {
        Ok(Command::Help) => {
            let settings =
                okapi_platform::config_directory().map(|directory| Settings::path(&directory));
            let history =
                okapi_platform::state_directory().map(|directory| History::path(&directory));
            let help = say(&Message::Help {
                settings: settings.as_deref(),
                history: history.as_deref(),
            });
            return informational(&mut output, language, &[&help]);
        }
        Ok(Command::Version) => {
            return informational(&mut output, language, &[&say(&Message::Version)]);
        }
        Ok(Command::Licenses) => {
            let header = say(&Message::Licenses);
            return informational(
                &mut output,
                language,
                &[&header, LICENSE, THIRD_PARTY_NOTICES, CRATES_NOTICES],
            );
        }
        Ok(Command::Run(run)) => Ok(run),
        Err(error) => Err(error),
    };
    if matches!(&run, Ok(run) if run.automatic) && automatic::is_off() {
        return ExitCode::from(exit::SUCCESS);
    }
    // Never as root: its journal would belong to root in the user's directory,
    // so this refusal is deliberately said on standard error only.
    if okapi_platform::running_as_root() {
        error_line(&say(&Message::RunningAsRoot));
        return ExitCode::from(exit::FAILURE);
    }
    let verbose = matches!(&run, Ok(run) if run.verbosity == Verbosity::Verbose);
    let on_write_failure: journal::WriteFailure = Box::new(move |error| {
        error_line(&text(language, &Message::JournalWriteFailed(error)));
    });
    let (journal, opening) = match journal::start(journal::CLI_FILE, verbose, on_write_failure) {
        Ok((path, opening)) => (Some(path), Some(opening)),
        Err(journal::Unavailable::NoStateDirectory) => {
            error_line(&say(&Message::StateDirectoryUnknown));
            (None, None)
        }
        Err(journal::Unavailable::Unopenable { path, error }) => {
            error_line(&say(&Message::JournalUnavailable(&path, &error)));
            (None, None)
        }
    };
    let _run = tracing::info_span!("run", pid = std::process::id()).entered();
    if let Some(opening) = &opening {
        opening.trace();
        if let journal::Rotation::Failed(error) = &opening.rotation {
            error_line(&say(&Message::JournalRotationFailed(error)));
        }
    }
    journal::trace_panics();
    let started = Instant::now();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        arguments = ?env::args_os().skip(1).collect::<Vec<_>>(),
        ?language,
        session_language = ?session,
        session = ?SESSION_VARIABLES.map(|name| (name, env::var_os(name))),
        journal = ?journal,
        "okapi started"
    );
    let code = match run {
        Ok(run) => run_scan(&run, language, journal.as_deref(), &mut output),
        Err(error) => {
            tracing::warn!(?error, "invalid arguments");
            error_line(&say(&Message::Argument(&error)));
            exit::INVALID_ARGUMENTS
        }
    };
    let code = match output.failure() {
        Some(error) => {
            error_line(&say(&Message::OutputFailed(error)));
            // An invalid command line stays the first thing to fix, and an
            // interruption is said (Ctrl-C, then an output that fails).
            let failed = if code == exit::INVALID_ARGUMENTS || code == exit::INTERRUPTED {
                code
            } else {
                exit::FAILURE
            };
            tracing::error!(computed = code, code = failed, "standard output failed");
            failed
        }
        None => code,
    };
    tracing::info!(code, elapsed = ?started.elapsed(), "okapi finished");
    ExitCode::from(code)
}

/// Writes `lines` for a command that scans nothing and keeps no journal.
fn informational(output: &mut Output, language: Language, lines: &[&str]) -> ExitCode {
    for line in lines {
        output.line(line);
    }
    match output.failure() {
        Some(error) => {
            error_line(&text(language, &Message::OutputFailed(error)));
            ExitCode::from(exit::FAILURE)
        }
        None => ExitCode::from(exit::SUCCESS),
    }
}

/// What a scan needs, read from the session, the settings and the command
/// line.
struct Prepared {
    variables: TemplateVariables,
    rules: RuleSet,
    options: ScanOptions,
    deletion_log: bool,
    /// For the automatic cleaning only.
    agreement: Option<Agreement>,
}

/// The settings (`None` when there are none) and their directory, or the exit
/// code of what keeps them from being read, said and traced: never none
/// instead of settings that cannot be read.
fn load_settings(language: Language) -> Result<(Option<Settings>, PathBuf), u8> {
    let Some(directory) = okapi_platform::config_directory() else {
        tracing::error!("no settings directory");
        error_line(&text(language, &Message::SettingsDirectoryUnknown));
        return Err(exit::FAILURE);
    };
    match Settings::load_if_any(&directory) {
        Ok(settings) => Ok((settings, directory)),
        Err(error) => {
            tracing::error!(%error, "settings unusable");
            error_line(&text(language, &Message::Store(&error)));
            Err(match error {
                StoreError::Unreadable { .. }
                | StoreError::BrokenLink { .. }
                | StoreError::NotAFile { .. }
                | StoreError::Unwritable { .. } => exit::FAILURE,
                StoreError::TooLarge { .. }
                | StoreError::Invalid { .. }
                | StoreError::UnsupportedVersion { .. } => exit::INVALID_ARGUMENTS,
            })
        }
    }
}

/// What the user agreed the automatic cleaning may remove, or the exit code
/// of what keeps it from removing anything, said and traced.
fn agree(config: &Path, settings: Option<Settings>, language: Language) -> Result<Agreement, u8> {
    let state = okapi_platform::state_directory();
    Agreement::read(config, state.as_deref(), settings).map_err(|refusal| {
        tracing::error!(?refusal, "automatic cleaning refused: nothing is analysed");
        refused(&refusal, language)
    })
}

/// Says why the automatic cleaning removes nothing; gives the exit code.
fn refused(refusal: &Refusal, language: Language) -> u8 {
    let message = match refusal {
        // Turned off in this very instant: as if it always was.
        Refusal::Withdrawn => return exit::SUCCESS,
        Refusal::NoStateDirectory => {
            error_line(&text(language, &Message::HistoryDirectoryUnknown));
            Message::AutomaticHistoryUnavailable
        }
        Refusal::Unreadable { path, .. } => Message::AutomaticUnreadable(path),
        Refusal::OtherSettings(path) => Message::AutomaticOtherSettings(path),
        Refusal::NoSettings(path) => Message::AutomaticNoSettings(path),
    };
    error_line(&text(language, &message));
    exit::FAILURE
}

/// The session's variables, the rules and the options; or the exit code of
/// what keeps the scan from starting, said and traced.
fn prepare(run: &Run, language: Language) -> Result<Prepared, u8> {
    let say = |message: &Message<'_>| text(language, message);
    let variables = okapi_platform::template_variables().map_err(|error| {
        tracing::error!(?error, "variables unavailable");
        error_line(&say(&Message::Variables(&error)));
        exit::FAILURE
    })?;
    let rules = RuleSet::embedded(Os::Linux).map_err(|error| {
        tracing::error!(?error, "embedded rules unreadable");
        error_line(&say(&Message::RulesUnavailable));
        exit::FAILURE
    })?;
    let (settings, config) = load_settings(language)?;
    let settings_path = Settings::path(&config);
    let agreement = if run.automatic {
        Some(agree(&config, settings.clone(), language)?)
    } else {
        None
    };
    let settings = settings.unwrap_or_default();
    let from_settings: Vec<PathBuf> = settings.exclusions.iter().map(PathBuf::from).collect();
    // Checked alone first, to say which file holds a broken exclusion.
    if let Err(error) = Exclusions::new(from_settings.iter().cloned()) {
        tracing::warn!(?error, path = %settings_path.display(), "settings exclusion refused");
        error_line(&say(&Message::SettingsExclusion(&settings_path, &error)));
        return Err(exit::INVALID_ARGUMENTS);
    }
    let written: Vec<PathBuf> = from_settings
        .into_iter()
        .chain(run.exclusions.iter().cloned())
        .collect();
    // Always the user's exclusions, never none as a fallback: an exclusion
    // that cannot be used stops the run.
    let exclusions = Exclusions::new(written.iter().cloned()).map_err(|error| {
        tracing::warn!(?error, "exclusion refused");
        error_line(&say(&Message::Exclusion(&error)));
        exit::INVALID_ARGUMENTS
    })?;
    // A path that does not exist as written is most likely a typing mistake
    // (matching ignores case, so it may still cover something): said before
    // anything is removed.
    let settings_count = settings.exclusions.len();
    for (index, missing) in written.iter().enumerate() {
        if !missing.is_absolute() || fs::symlink_metadata(missing).is_ok() {
            continue;
        }
        let in_settings = index < settings_count;
        tracing::warn!(path = %missing.display(), in_settings, "exclusion matches nothing");
        error_line(&say(&if in_settings {
            Message::SettingsExclusionMissing(&settings_path, missing)
        } else {
            Message::ExclusionMissing(missing)
        }));
    }
    let now = SystemTime::now();
    let min_age = match (run.min_age, settings.min_age_minutes) {
        (Some(age), _) => age,
        (None, Some(minutes)) => settings_min_age(minutes, now)
            // Beyond the clock, the age would stop the scan without naming
            // the settings: said here, where they are known to be the cause.
            .ok_or_else(|| {
                tracing::warn!(minutes, "settings minimum age beyond the clock");
                error_line(&say(&Message::SettingsMinAge(&settings_path, minutes)));
                exit::INVALID_ARGUMENTS
            })?,
        (None, None) => DEFAULT_MIN_AGE,
    };
    let min_age = if run.automatic {
        automatic::min_age(min_age)
    } else {
        min_age
    };
    let admin_operations = settings.admin_operations && !run.automatic;
    let custom_folders = settings
        .custom_folders
        .iter()
        .map(|folder| CustomFolder::new(PathBuf::from(folder)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            tracing::warn!(?error, path = %settings_path.display(), "settings folder to clean refused");
            error_line(&say(&Message::SettingsCustomFolder(&settings_path, &error)));
            exit::INVALID_ARGUMENTS
        })?;
    // Walked only when asked for by name: a run never reads the user's own
    // folders unasked (and never cleans them, left to choose).
    let custom_folders = if run.categories.contains(&Category::Custom) {
        if custom_folders.is_empty() {
            tracing::info!(path = %settings_path.display(), "user's folders asked for, none in the settings");
        }
        custom_folders
    } else {
        Vec::new()
    };
    tracing::info!(?min_age, exclusions = ?written, ?custom_folders, deletion_log = settings.deletion_log, admin_operations, automatic = run.automatic, "effective options");
    Ok(Prepared {
        variables,
        rules,
        options: ScanOptions::new(now, min_age, exclusions)
            .with_custom_folders(custom_folders)
            .with_categories(run.categories.clone())
            .with_admin(admin_operations),
        deletion_log: settings.deletion_log,
        agreement,
    })
}

/// Traces each group found, with what the run does with it.
fn trace_groups(groups: &[output::GroupSummary]) {
    for group in groups {
        tracing::info!(
            label = %group.label,
            rules = ?group.rules,
            entries = group.entries.len(),
            bytes = group.bytes,
            preselected = group.preselected,
            cache_reset = group.cache_reset,
            needs_admin = group.needs_admin,
            decision = ?group.decision,
            "group found"
        );
    }
}

/// Whether the cleaning must have its history line: for the deletion log
/// asked for, or as nobody watches it.
const fn requires_line(run: &Run, deletion_log: bool) -> bool {
    deletion_log || run.automatic
}

/// Adds the cleaning to the history, an automatic one only if it removed
/// something; whether a line it requires is lost, said and traced.
fn loses_required_line(
    history: &mut History,
    receipt: &CleanReceipt,
    run: &Run,
    deletion_log: bool,
    language: Language,
) -> bool {
    if run.automatic && !automatic::removed_any(receipt) {
        return false;
    }
    match history.record_cleaning(receipt, deletion_log, run.automatic) {
        Ok(()) => false,
        Err(error) => {
            error_line(&text(language, &Message::HistoryNotRecorded(&error)));
            requires_line(run, deletion_log)
        }
    }
}

/// The history, opened before a cleaning (none for a scan alone): with a
/// deletion log asked for, or for an automatic cleaning, a history that
/// cannot be kept stops the run before anything is removed.
fn open_history(run: &Run, deletion_log: bool, language: Language) -> Result<Option<History>, u8> {
    if !run.clean {
        return Ok(None);
    }
    let directory = okapi_platform::state_directory();
    let say = |unavailable: &HistoryUnavailable| match unavailable {
        HistoryUnavailable::NoDirectory => {
            error_line(&text(language, &Message::HistoryDirectoryUnknown));
        }
        HistoryUnavailable::Store(error) => error_line(&text(language, &Message::Store(error))),
    };
    match History::open_for_cleaning(directory.as_deref(), requires_line(run, deletion_log)) {
        Ok(Opened::Open(history)) => Ok(Some(history)),
        Ok(Opened::Unavailable(unavailable)) => {
            say(&unavailable);
            error_line(&text(language, &Message::HistoryContinues));
            Ok(None)
        }
        Err(unavailable) => {
            say(&unavailable);
            error_line(&text(
                language,
                &if run.automatic {
                    Message::AutomaticHistoryUnavailable
                } else {
                    Message::DeletionLogUnavailable
                },
            ));
            Err(exit::FAILURE)
        }
    }
}

/// What kept the scan from looking at or offering anything.
fn stops_of(report: &ScanReport) -> Vec<&Stop> {
    report
        .issues()
        .iter()
        .filter_map(|issue| match issue {
            ScanIssue::Stopped(stop) => Some(stop),
            _ => None,
        })
        .collect()
}

/// Whether the run may clean once its analysis is done: an automatic one,
/// only if what the user agreed to has not changed meanwhile. Or the exit
/// code of what fails the run, said and traced.
fn may_clean(
    run: &Run,
    scan_stops: &[&Stop],
    agreement: Option<&Agreement>,
    language: Language,
) -> Result<bool, u8> {
    if !run.clean || !scan_stops.is_empty() {
        return Ok(false);
    }
    if !run.automatic {
        return Ok(true);
    }
    agreement.map_or(Ok(false), |agreement| {
        agreement.still_holds().map_err(|refusal| {
            tracing::error!(?refusal, "automatic cleaning refused: nothing is cleaned");
            refused(&refusal, language)
        })
    })
}

/// Says and traces an identifier of `receipt` the analysis never gave, a
/// defect of this command line.
fn report_unknown_identifiers(receipt: &CleanReceipt, language: Language) {
    if receipt
        .outcomes()
        .iter()
        .any(|outcome| outcome.path().is_none())
    {
        tracing::error!("an unknown identifier reached the cleaning");
        error_line(&text(language, &Message::InternalDefect));
    }
}

/// Scans, cleans with `--clean`, writes what happened; gives the exit code.
/// Ctrl-C cancels what runs, which still ends cleanly ([`interrupt`]).
fn run_scan(run: &Run, language: Language, journal: Option<&Path>, output: &mut Output) -> u8 {
    tracing::info!(options = ?run, "run options");
    let mut interrupt = Interrupt::set();
    let watch = interrupt::watch(interrupt.as_ref());
    let Prepared {
        variables,
        rules,
        options,
        deletion_log,
        agreement,
    } = match prepare(run, language) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    let mut history = match open_history(run, deletion_log, language) {
        Ok(history) => history,
        Err(code) => return code,
    };
    let report = scan_watched(&rules, &variables, &options, &watch);
    let unchecked = agreement.as_ref().map(Agreement::unchecked);
    let groups = summaries(&report, unchecked.unwrap_or(&BTreeSet::new()));
    trace_groups(&groups);
    let scan_stops = stops_of(&report);
    let cleans = match may_clean(run, &scan_stops, agreement.as_ref(), language) {
        Ok(cleans) => cleans,
        Err(code) => return code,
    };
    let receipt = cleans.then(|| {
        let ids: Vec<ItemId> = groups
            .iter()
            .filter(|group| group.decision == Decision::Selected)
            .flat_map(|group| group.ids.iter().copied())
            .collect();
        if let Some(interrupt) = &mut interrupt {
            interrupt.cancels_only();
        }
        clean_watched(&report, &ids, &rules, &variables, &options, &watch)
    });
    // Recorded before anything is shown: an output that blocks (a pipe, a
    // pager) and an interruption there must not leave a cleaning without
    // its line.
    let lost_line = match (&mut history, &receipt) {
        (Some(history), Some(receipt)) => {
            loses_required_line(history, receipt, run, deletion_log, language)
        }
        _ => false,
    };
    // Said before a second Ctrl-C may end the run again.
    if let Some(receipt) = &receipt {
        report_unknown_identifiers(receipt, language);
    }
    if let Some(interrupt) = &mut interrupt {
        interrupt.ends_again();
    }
    let clean_stops: &[Stop] = receipt.as_ref().map_or(&[], CleanReceipt::stops);
    // Said on standard error whatever the verbosity: nothing was looked at or
    // offered, or nothing was cleaned.
    for stop in &scan_stops {
        error_line(&text(language, &Message::Stop(stop)));
    }
    for stop in clean_stops {
        error_line(&text(language, &Message::CleaningStopped(stop)));
    }
    let stops: Vec<&Stop> = scan_stops.into_iter().chain(clean_stops).collect();
    let shown = Shown {
        language,
        report: &report,
        groups: &groups,
        receipt: receipt.as_ref(),
        clean: run.clean,
        verbosity: run.verbosity,
        stopped: !stops.is_empty(),
        journal,
    };
    if run.json {
        shown.write_json(output);
    } else {
        shown.write_text(output);
    }
    let (found_entries, found_bytes) = shown.found();
    tracing::info!(
        found_entries,
        found_bytes,
        removed_bytes = receipt.as_ref().map_or(0, CleanReceipt::removed_bytes),
        stops = stops.len(),
        issues = report.issues().len(),
        "run summary"
    );
    let results = receipt
        .iter()
        .flat_map(|receipt| receipt.outcomes().iter().map(CleanOutcome::result));
    let code = exit::exit_code(stops, found_entries, results);
    if code == exit::INTERRUPTED {
        tracing::warn!("interrupted by the user (Ctrl-C)");
    }
    if lost_line {
        tracing::error!(
            computed = code,
            "the history line this cleaning requires is missing"
        );
    }
    exit::with_required_line(code, lost_line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automatic::tests::User;

    fn run(argument: &str) -> Run {
        match args::parse([argument.into()]).unwrap() {
            Command::Run(run) => run,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_automatic_cleaning_needs_an_agreement_that_still_holds() {
        let user = User::new();
        let agreement = user.agreement().unwrap();
        let may_clean = |argument, stops: &[&Stop], agreement| {
            super::may_clean(&run(argument), stops, agreement, Language::English)
        };
        assert_eq!(may_clean("automatic", &[], Some(&agreement)), Ok(true));
        assert_eq!(
            may_clean("automatic", &[&Stop::Cancelled], Some(&agreement)),
            Ok(false)
        );
        assert_eq!(may_clean("automatic", &[], None), Ok(false));
        user.uncheck(&["npm"]);
        assert_eq!(
            may_clean("automatic", &[], Some(&agreement)),
            Ok(false),
            "changed"
        );
        assert_eq!(may_clean("--clean", &[], None), Ok(true), "asked for");
        assert_eq!(may_clean("--json", &[], None), Ok(false), "a scan alone");
    }

    #[test]
    fn an_automatic_cleaning_without_settings_fails() {
        let user = User::new();
        let agreement = user.agreement().unwrap();
        user.lose_settings();
        let refusal = user.agreement().unwrap_err();
        assert_eq!(refused(&refusal, Language::English), exit::FAILURE);
        assert_eq!(
            may_clean(&run("automatic"), &[], Some(&agreement), Language::English),
            Err(exit::FAILURE),
            "gone during the analysis"
        );
    }
}
