//! The results of an analysis: the groups found, shown under the categories
//! chosen, which are checked, and what a cleaning would take. Plain Rust over
//! plain facts of each group, tested without a report; the report itself, and
//! its identifiers, stay with the screen (invariant 1).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use okapi_engine::{Category, MaintenanceFound, Origin, OriginKey, ScanGroup};
use okapi_rules::{
    AgeDays, BrowserKind, CleanupAction, Effect, Label, Language, RuleSet, TargetDeletion,
};
use okapi_tools::docker::Access;

use crate::shown::from_home;
use crate::sorting::{self, Column, Sorting};

/// What sets the description of one rule apart from the next, in a group
/// that joins several.
const PARAGRAPH: &str = "\n\n";

/// What the rules of a group say they remove, in `language`: one paragraph
/// per text of theirs (the engine gives each once), in their order; empty
/// when none says.
fn described(language: Language, descriptions: &[Label]) -> String {
    descriptions
        .iter()
        .map(|description| okapi_rules::description(language, description.as_str()))
        .collect::<Vec<_>>()
        .join(PARAGRAPH)
}

/// The label `english` of a group in `language`, under its browser's line
/// and anywhere else; the trash of the volume mounted at `volume` is named
/// after it, to tell which disk it empties.
fn labels(
    language: Language,
    english: &str,
    browser: Option<BrowserKind>,
    volume: Option<&Path>,
) -> (String, String) {
    let label = okapi_rules::label(language, english);
    if let Some(mount_point) = volume {
        let named = format!("{label} ({})", okapi_engine::volume_name(mount_point));
        return (named.clone(), named);
    }
    (
        label.to_owned(),
        okapi_rules::group_label(language, browser, english),
    )
}

/// `description`, its `{days}` filled with the age the scan of `scanned_at`
/// applied to what `group` offers (its rule's, or the user's when greater),
/// in whole days: the youngest of its entries', so that nothing offered is
/// younger than said.
fn aged(description: String, group: &ScanGroup, scanned_at: SystemTime) -> String {
    let youngest = group
        .items()
        .iter()
        .filter_map(|item| scanned_at.duration_since(item.cutoff()).ok())
        .min();
    let filled = match youngest {
        Some(age) => okapi_rules::filled(&description, &[("days", AgeDays::whole_days(age))]),
        None => description,
    };
    if filled.contains('{') {
        tracing::warn!(origins = ?group.origins(), description = %filled, "a placeholder of a group's description left unfilled");
    }
    filled
}

/// The values of the placeholders of the description of a rule that runs
/// `action`, by name: from the code that runs it, their one source.
#[must_use]
const fn description_values(action: CleanupAction) -> &'static [(&'static str, u64)] {
    match action {
        CleanupAction::JournalVacuum => okapi_helper::JOURNAL_DESCRIPTION_VALUES,
        CleanupAction::DockerBuildPrune => okapi_tools::docker::DESCRIPTION_VALUES,
        CleanupAction::UvPrune
        | CleanupAction::PnpmPrune
        | CleanupAction::WindowsComponents
        | CleanupAction::DeliveryOptimization => &[],
    }
}

/// What prunes uv's cache: the user runs it, Okapi only shows it.
const UV_PRUNE: &str = "uv cache prune";
/// What prunes pnpm's store, as [`UV_PRUNE`].
const PNPM_PRUNE: &str = "pnpm store prune";

/// The command the user runs for the maintenance `action`, when it is one
/// Okapi only shows (invariant 4): its one source, never a rule.
#[must_use]
pub const fn by_hand_command(action: CleanupAction) -> Option<&'static str> {
    match action {
        CleanupAction::UvPrune => Some(UV_PRUNE),
        CleanupAction::PnpmPrune => Some(PNPM_PRUNE),
        CleanupAction::JournalVacuum
        | CleanupAction::DockerBuildPrune
        | CleanupAction::WindowsComponents
        | CleanupAction::DeliveryOptimization => None,
    }
}

/// What the results need of one group of the report, of a target only root
/// may read ([`GroupFacts::unseen`]), of a maintenance root runs
/// ([`GroupFacts::maintenance`]), of Docker's prune
/// ([`GroupFacts::daemon_operation`]), or of one the user runs
/// ([`GroupFacts::by_hand`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupFacts {
    /// Its label: under its browser's line, a browser's cache needs no more.
    pub label: String,
    /// Its label anywhere else: a browser's cache by its browser's name too.
    pub label_alone: String,
    /// What its rules say they remove, one paragraph per text of
    /// theirs; empty when none says.
    pub description: String,
    /// The browser whose cache it is.
    pub browser: Option<BrowserKind>,
    pub categories: BTreeSet<Category>,
    pub preselection: Preselection,
    pub needs_admin: bool,
    /// The targets the privileged helper is asked for to clean the group,
    /// by the path the rules write them with: only when every rule of the
    /// group is one of its targets (a group that joins another rule is never
    /// the helper's to clean).
    pub targets: Option<BTreeSet<String>>,
    /// Where a group that needs the administrator stands.
    pub admin: AdminState,
    /// Checked before the user chooses: the engine's one rule.
    pub checked_by_default: bool,
    /// The keys of all its rules. The user's choice of it is kept by them
    /// only when it is checked by default: a group left to choose or the
    /// administrator's always starts unchecked (D-13).
    pub keys: BTreeSet<OriginKey>,
    /// What the user's own scan saw of it. [`Self::numbers`] are shown.
    pub seen: Seen,
    /// Who runs its maintenance when not Okapi (Docker, or the user): the
    /// line is then never a group of the report.
    pub run_by: Option<RunBy>,
}

/// Who runs a maintenance Okapi neither scans nor cleans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunBy {
    /// Docker, asked by the cleaning.
    Docker(DaemonOperation),
    /// The user, the command shown to copy (invariant 4).
    User { command: &'static str },
}

/// Docker's prune of its build cache, asked on `socket`, and whether Docker
/// accepts the user, both as found at the analysis (the cleaning never
/// looks for another socket).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonOperation {
    pub socket: PathBuf,
    pub access: Access,
}

/// What a maintenance's description says, in `language`, its placeholders
/// filled by the code that runs it; empty when its rule says nothing.
fn maintenance_description(found: &MaintenanceFound, language: Language) -> String {
    let description = found
        .description()
        .map(|description| {
            okapi_rules::filled(
                okapi_rules::description(language, description.as_str()),
                description_values(found.action()),
            )
        })
        .unwrap_or_default();
    if description.contains('{') {
        tracing::warn!(origin = ?found.origin(), %description, "a placeholder of a maintenance's description left unfilled");
    }
    description
}

/// Whether the rules of a line preselect it, and why not (invariant 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preselection {
    Preselected,
    /// A performance cache: emptying it slows the next launch.
    CacheReset,
    /// The trash: what goes from it is gone for good.
    GoneForGood,
    /// Left to the user for another reason: a maintenance, a temporary
    /// directory outside `/tmp`, what may not come back.
    ToChoose,
}

impl Preselection {
    /// What rules preselected or not, cache resets or not, emptying a trash
    /// or not, say.
    #[must_use]
    pub const fn of(preselected: bool, cache_reset: bool, trash: bool) -> Self {
        match (preselected, cache_reset, trash) {
            // Whatever else is said of it: never checked beforehand.
            (_, _, true) => Self::GoneForGood,
            (true, _, false) => Self::Preselected,
            (false, true, false) => Self::CacheReset,
            (false, false, false) => Self::ToChoose,
        }
    }

    #[must_use]
    pub fn is_preselected(self) -> bool {
        self == Self::Preselected
    }
}

/// What the user's own scan saw of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// It counted it.
    Counted { entries: usize, bytes: u64 },
    /// It could not read it (a root only root may open): only root's scan
    /// says what it holds.
    Unreadable,
    /// A maintenance, never scanned: its operation says what it would
    /// remove (root's scan, for the journal's vacuum).
    Operation,
}

/// Where a group that needs the administrator stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminState {
    /// Out of reach: the rights are not obtained yet, or the group is not
    /// one the helper may clean.
    Locked,
    /// Root's scan offers it: it may be checked, and shows root's numbers,
    /// which go with it when it is locked again.
    Unlocked { entries: usize, bytes: u64 },
    /// Root's scan offers nothing of it.
    NothingToClean,
}

impl GroupFacts {
    /// What the results need of `group`, its label in `language` (a folder
    /// the user chose by its path, `~` standing for `home`, never
    /// translated); `targets` names each rule the privileged helper may be
    /// asked for; `scanned_at` is the instant the scan measured ages from.
    #[must_use]
    pub fn of(
        group: &ScanGroup,
        language: Language,
        targets: &BTreeMap<Origin, String>,
        home: Option<&Path>,
        scanned_at: SystemTime,
    ) -> Self {
        let english = group.label().as_str();
        let needs_admin = group.needs_admin();
        let checked_by_default = group.is_checked_by_default();
        let (label, label_alone) = match group.custom_folder() {
            Some(folder) => {
                let shown = from_home(folder.path(), home);
                (shown.clone(), shown)
            }
            None => labels(language, english, group.browser(), group.volume()),
        };
        Self {
            label,
            label_alone,
            description: aged(
                described(language, group.descriptions()),
                group,
                scanned_at,
            ),
            browser: group.browser(),
            categories: Category::of_group(group.origins()),
            preselection: Preselection::of(
                group.is_selected_by_default(),
                group.is_cache_reset(),
                group.is_trash(),
            ),
            needs_admin,
            targets: needs_admin
                .then(|| {
                    group
                        .origins()
                        .iter()
                        .map(|origin| targets.get(origin).cloned())
                        .collect::<Option<BTreeSet<_>>>()
                })
                .flatten()
                .filter(|targets| !targets.is_empty())
                .or_else(|| {
                    if needs_admin {
                        tracing::info!(origins = ?group.origins(), "a group that needs the administrator, out of the helper's reach");
                    }
                    None
                }),
            admin: AdminState::Locked,
            checked_by_default,
            keys: group.origins().iter().map(Origin::key).collect(),
            seen: Seen::Counted {
                entries: group.items().len(),
                bytes: group.total_size(),
            },
            run_by: None,
        }
    }

    /// What the results need of the target of `origin`, whose root the
    /// user's own scan could not read: a line root's scan alone sets
    /// ([`Self::waiting_for_root`]). `None` unless it is a target the
    /// privileged helper may be asked for (`targets`, by the path it is asked
    /// by), of the system rules of `rules`: root's scan could not tell more
    /// of another.
    #[must_use]
    pub fn unseen(
        origin: &Origin,
        rules: &RuleSet,
        language: Language,
        targets: &BTreeMap<Origin, String>,
    ) -> Option<Self> {
        let name = targets.get(origin)?;
        let target = rules
            .system()
            .clean_targets()
            .iter()
            .find(|target| Origin::of_target(target) == *origin)?;
        let descriptions: Vec<Label> = target.description().cloned().into_iter().collect();
        let deletion = match target.effect() {
            Effect::Delete(deletion) => Some(deletion),
            Effect::Maintenance { .. } => None,
        };
        let preselection = Preselection::of(
            target.is_selected_by_default(),
            deletion.is_some_and(TargetDeletion::is_cache_reset),
            deletion.is_some_and(TargetDeletion::is_trash),
        );
        Some(Self::waiting_for_root(
            origin,
            name,
            okapi_rules::label(language, target.subcategory().as_str()),
            described(language, &descriptions),
            preselection,
            Seen::Unreadable,
        ))
    }

    /// What the results need of the maintenance `found`, its texts in
    /// `language`, its description showing the helper's limits: a line root's
    /// scan alone sets ([`Self::waiting_for_root`]), what it would remove
    /// unknown until then. `None` for a maintenance the privileged helper
    /// does not run (`targets`, by the path it is asked by): no line offers
    /// it.
    #[must_use]
    pub fn maintenance(
        found: &MaintenanceFound,
        language: Language,
        targets: &BTreeMap<Origin, String>,
    ) -> Option<Self> {
        let origin = found.origin();
        let Some(name) = targets.get(origin) else {
            tracing::debug!(?origin, action = ?found.action(), "a maintenance found that no line offers");
            return None;
        };
        tracing::info!(
            ?origin,
            target = name,
            "a maintenance root runs: waits for the rights"
        );
        Some(Self::waiting_for_root(
            origin,
            name,
            okapi_rules::label(language, found.label().as_str()),
            maintenance_description(found, language),
            Preselection::ToChoose,
            Seen::Operation,
        ))
    }

    /// What the results need of the maintenance `found` Docker runs for the
    /// user's session (`daemon`: on its socket), its texts in `language`: a
    /// line the user checks, never before choosing (invariant 5), but when
    /// Docker refuses the user; what it would remove unknown (nothing is
    /// scanned), and never a group of the report (invariant 1).
    #[must_use]
    pub fn daemon_operation(
        found: &MaintenanceFound,
        language: Language,
        daemon: DaemonOperation,
    ) -> Self {
        let origin = found.origin();
        tracing::info!(?origin, ?daemon, "a maintenance Docker runs");
        Self {
            run_by: Some(RunBy::Docker(daemon)),
            ..Self::of_rule(
                origin,
                okapi_rules::label(language, found.label().as_str()),
                maintenance_description(found, language),
                Preselection::ToChoose,
                Seen::Operation,
                false,
            )
        }
    }

    /// What the results need of the maintenance `found` the user runs by
    /// hand, its texts in `language`: a line never checked (invariant 5),
    /// its command shown to copy, never run (invariant 4); none for a
    /// maintenance that is not the user's.
    #[must_use]
    pub fn by_hand(found: &MaintenanceFound, language: Language) -> Option<Self> {
        let command = by_hand_command(found.action())?;
        let origin = found.origin();
        tracing::info!(?origin, command, "a maintenance the user does by hand");
        Some(Self {
            run_by: Some(RunBy::User { command }),
            ..Self::of_rule(
                origin,
                okapi_rules::label(language, found.label().as_str()),
                maintenance_description(found, language),
                Preselection::ToChoose,
                Seen::Operation,
                false,
            )
        })
    }

    /// The line of the rule `origin` that root's scan alone sets, asked of
    /// the helper by `name`: the administrator's, locked until then, never
    /// checked before the user chooses (invariant 5).
    fn waiting_for_root(
        origin: &Origin,
        name: &str,
        label: &str,
        description: String,
        preselection: Preselection,
        seen: Seen,
    ) -> Self {
        Self {
            targets: Some(BTreeSet::from([name.to_owned()])),
            ..Self::of_rule(origin, label, description, preselection, seen, true)
        }
    }

    /// The line of the rule `origin` alone, labelled `label`.
    fn of_rule(
        origin: &Origin,
        label: &str,
        description: String,
        preselection: Preselection,
        seen: Seen,
        needs_admin: bool,
    ) -> Self {
        Self {
            label: label.to_owned(),
            label_alone: label.to_owned(),
            description,
            browser: None,
            categories: Category::of_group(std::slice::from_ref(origin)),
            preselection,
            needs_admin,
            targets: None,
            admin: AdminState::Locked,
            checked_by_default: okapi_engine::checked_by_default(
                preselection.is_preselected(),
                needs_admin,
            ),
            keys: BTreeSet::from([origin.key()]),
            seen,
            run_by: None,
        }
    }

    /// The command its line shows to copy: the one the user runs by hand;
    /// none for any other line.
    #[must_use]
    pub const fn command(&self) -> Option<&'static str> {
        match &self.run_by {
            Some(RunBy::User { command }) => Some(*command),
            Some(RunBy::Docker(_)) | None => None,
        }
    }

    /// Whether its checkbox may be checked: a group the user removes, one
    /// root's scan offers, or Docker's prune when Docker accepts the user;
    /// never one the user runs by hand.
    #[must_use]
    pub fn is_checkable(&self) -> bool {
        match &self.run_by {
            Some(RunBy::Docker(daemon)) => daemon.access == Access::Allowed,
            Some(RunBy::User { .. }) => false,
            None => !self.needs_admin || matches!(self.admin, AdminState::Unlocked { .. }),
        }
    }

    /// Its entries and size as shown: root's once its scan set the group
    /// (none when it offers nothing of it), the user's own scan's otherwise
    /// (none when it could not read it, nor for a maintenance it never
    /// scans).
    #[must_use]
    pub fn numbers(&self) -> (usize, u64) {
        match self.admin {
            AdminState::Unlocked { entries, bytes } => (entries, bytes),
            AdminState::NothingToClean => (0, 0),
            AdminState::Locked => match self.seen {
                Seen::Counted { entries, bytes } => (entries, bytes),
                Seen::Unreadable | Seen::Operation => (0, 0),
            },
        }
    }
}

/// A checkbox over several groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Checked,
    Unchecked,
    Partial,
}

/// One line of the results, in a list whose length never changes: folding a
/// category or a browser hides what is below, so the focus stays where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Category {
        category: Category,
        state: CheckState,
        /// Its checkbox does something: it has a group checked, or one
        /// checked by default to check.
        enabled: bool,
        folded: bool,
        entries: usize,
        bytes: u64,
    },
    /// A browser under the browsers' category, over the groups of its caches.
    Browser {
        browser: BrowserKind,
        state: CheckState,
        enabled: bool,
        folded: bool,
        hidden: bool,
        entries: usize,
        bytes: u64,
    },
    Group {
        index: usize,
        checked: bool,
        hidden: bool,
        /// Under its browser's line.
        nested: bool,
        /// Its description unfolded.
        explained: bool,
    },
}

/// What the groups may be sorted by within their category, and the caches
/// within their browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    /// The label shown, from A.
    Name,
    /// The entries found, the most first.
    Entries,
    /// The size found, the largest first.
    Size,
}

impl Column for SortColumn {
    fn descending_first(self) -> bool {
        self != Self::Name
    }
}

/// What a category shows under its line: a group, or a browser over the
/// groups of its caches.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    Group(usize),
    Browser(BrowserKind, Vec<usize>),
}

/// The groups of an analysis, by category chosen, and the user's choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Results {
    groups: Vec<GroupFacts>,
    chosen: BTreeSet<Category>,
    checked: BTreeSet<usize>,
    folded: BTreeSet<Category>,
    folded_browsers: BTreeSet<BrowserKind>,
    /// The groups whose description is unfolded, by their index.
    explained: BTreeSet<usize>,
    /// How the groups are sorted in their category; none, in the order of
    /// the rules.
    sorting: Option<Sorting<SortColumn>>,
}

impl Results {
    /// The groups of an analysis of `chosen`: those of its report, by their
    /// index there, then those root's scan alone sets
    /// ([`GroupFacts::unseen`], [`GroupFacts::maintenance`]) and Docker's
    /// prune ([`GroupFacts::daemon_operation`]) and the maintenances the
    /// user runs by hand ([`GroupFacts::by_hand`]), which no index
    /// of the report names (invariant 1);
    /// those the engine checks by default are checked, when they may be.
    #[must_use]
    pub fn new(groups: Vec<GroupFacts>, chosen: BTreeSet<Category>) -> Self {
        let checked = groups
            .iter()
            .enumerate()
            .filter(|(_, group)| group.checked_by_default && group.is_checkable())
            .map(|(index, _)| index)
            .collect();
        Self {
            groups,
            chosen,
            checked,
            folded: BTreeSet::new(),
            folded_browsers: BTreeSet::new(),
            explained: BTreeSet::new(),
            sorting: None,
        }
    }

    /// How the groups are sorted; none, in the order of the rules.
    #[must_use]
    pub const fn sorting(&self) -> Option<Sorting<SortColumn>> {
        self.sorting
    }

    /// Sorts the groups by `column` within their category, or the other way
    /// when they are sorted by it already; what is checked never changes.
    pub fn sort_by(&mut self, column: SortColumn) {
        self.sorting = Some(
            self.sorting
                .map_or_else(|| Sorting::by(column), |sorting| sorting.clicked(column)),
        );
    }

    /// Unchecks, right after [`Self::new`] (then only the groups checked by
    /// default are checked), those the user unchecked before: with one of
    /// their rules in `unchecked`. It only ever unchecks: no choice kept
    /// checks a group (invariant 5).
    #[must_use]
    pub fn unchecking(mut self, unchecked: &BTreeSet<OriginKey>) -> Self {
        let groups = &self.groups;
        let applied: BTreeSet<&OriginKey> = self
            .checked
            .iter()
            .flat_map(|index| groups[*index].keys.intersection(unchecked))
            .collect();
        self.checked
            .retain(|index| !okapi_engine::unchecked_by_choice(&groups[*index].keys, unchecked));
        let here = unchecked
            .iter()
            .filter(|key| groups.iter().any(|group| group.keys.contains(*key)))
            .count();
        tracing::info!(
            ?applied,
            not_in_this_analysis = unchecked.len() - here,
            "choices kept: groups unchecked"
        );
        self
    }

    /// Keeps in `unchecked` what the user changed since `before`, the groups
    /// checked then: the rules of each group checked by default whose box
    /// changed, removed when it is checked, added when not; never those of
    /// another group (D-13). Any other group, absent from this report or
    /// untouched, keeps its choice. Whether `unchecked` changed.
    pub fn remember(&self, before: &BTreeSet<usize>, unchecked: &mut BTreeSet<OriginKey>) -> bool {
        let mut changed = false;
        for index in before.symmetric_difference(&self.checked) {
            let Some(group) = self
                .groups
                .get(*index)
                .filter(|group| group.checked_by_default)
            else {
                continue;
            };
            let checked = self.checked.contains(index);
            for key in &group.keys {
                changed |= if checked {
                    unchecked.remove(key)
                } else {
                    unchecked.insert(key.clone())
                };
            }
            tracing::debug!(index, checked, keys = ?group.keys, "choice kept");
        }
        changed
    }

    #[must_use]
    pub fn group(&self, index: usize) -> Option<&GroupFacts> {
        self.groups.get(index)
    }

    /// Where a group is shown: the first of its categories that was chosen,
    /// never one the user left out (a shared group is shown once).
    fn category_of(&self, group: &GroupFacts) -> Option<Category> {
        Category::ALL.into_iter().find(|category| {
            group.categories.contains(category)
                && Category::is_chosen(&BTreeSet::from([*category]), &self.chosen)
        })
    }

    /// The category the group of `index` is shown under.
    #[must_use]
    pub fn shown_under(&self, index: usize) -> Option<Category> {
        self.groups
            .get(index)
            .and_then(|group| self.category_of(group))
    }

    fn groups_under(&self, category: Category) -> impl Iterator<Item = usize> + '_ {
        self.groups
            .iter()
            .enumerate()
            .filter(move |(_, group)| self.category_of(group) == Some(category))
            .map(|(index, _)| index)
    }

    /// The browser line a group is shown under: a browser's cache shown
    /// under the browsers' category.
    fn browser_of(&self, index: usize) -> Option<BrowserKind> {
        self.groups[index]
            .browser
            .filter(|_| self.shown_under(index) == Some(Category::Browsers))
    }

    /// Those of `groups` a checkbox reaches: never one that needs the
    /// administrator and root's scan does not offer.
    fn selectable(&self, groups: &[usize]) -> Vec<usize> {
        groups
            .iter()
            .copied()
            .filter(|index| self.groups[*index].is_checkable())
            .collect()
    }

    fn state(&self, groups: &[usize]) -> CheckState {
        let (mut checked, mut unchecked) = (false, false);
        for index in self.selectable(groups) {
            if self.checked.contains(&index) {
                checked = true;
            } else {
                unchecked = true;
            }
        }
        match (checked, unchecked) {
            (true, false) => CheckState::Checked,
            (true, true) => CheckState::Partial,
            (false, _) => CheckState::Unchecked,
        }
    }

    /// Whether a checkbox over `groups` does something: one is checked, or
    /// one checked by default is there to check.
    fn does_something(&self, groups: &[usize]) -> bool {
        self.selectable(groups)
            .into_iter()
            .any(|index| self.checked.contains(&index) || self.groups[index].checked_by_default)
    }

    fn sizes(&self, groups: &[usize]) -> (usize, u64) {
        groups.iter().fold((0, 0), |(entries, bytes), index| {
            let (group_entries, group_bytes) = self.groups[*index].numbers();
            (entries + group_entries, bytes.saturating_add(group_bytes))
        })
    }

    /// The lines shown, categories in the order of the rules, each followed
    /// by its groups; a browser's caches under their browser's line.
    #[must_use]
    pub fn rows(&self) -> Vec<Line> {
        let mut rows = Vec::new();
        for category in Category::ALL {
            let groups: Vec<usize> = self.groups_under(category).collect();
            if groups.is_empty() {
                continue;
            }
            let folded = self.folded.contains(&category);
            let (entries, bytes) = self.sizes(&groups);
            rows.push(Line::Category {
                category,
                state: self.state(&groups),
                enabled: self.does_something(&groups),
                folded,
                entries,
                bytes,
            });
            for shown in self.arranged(&groups) {
                match shown {
                    Shown::Group(index) => rows.push(self.group_line(index, folded, false)),
                    Shown::Browser(browser, caches) => {
                        let browser_folded = self.folded_browsers.contains(&browser);
                        let (entries, bytes) = self.sizes(&caches);
                        rows.push(Line::Browser {
                            browser,
                            state: self.state(&caches),
                            enabled: self.does_something(&caches),
                            folded: browser_folded,
                            hidden: folded,
                            entries,
                            bytes,
                        });
                        rows.extend(
                            caches.into_iter().map(|cache| {
                                self.group_line(cache, folded || browser_folded, true)
                            }),
                        );
                    }
                }
            }
        }
        rows
    }

    /// What a category's `groups` show under its line: a browser in place
    /// of its first cache, its caches under it; sorted as asked, the order
    /// of the rules kept between equals.
    fn arranged(&self, groups: &[usize]) -> Vec<Shown> {
        let mut shown = Vec::new();
        let mut browsers_shown = BTreeSet::new();
        for &index in groups {
            let Some(browser) = self.browser_of(index) else {
                shown.push(Shown::Group(index));
                continue;
            };
            if browsers_shown.insert(browser) {
                let caches = groups
                    .iter()
                    .copied()
                    .filter(|other| self.browser_of(*other) == Some(browser))
                    .collect();
                shown.push(Shown::Browser(browser, caches));
            }
        }
        if let Some(sorting) = self.sorting {
            for each in &mut shown {
                if let Shown::Browser(_, caches) = each {
                    caches.sort_by(|left, right| {
                        self.compare(sorting, &Shown::Group(*left), &Shown::Group(*right), true)
                    });
                }
            }
            shown.sort_by(|left, right| self.compare(sorting, left, right, false));
        }
        shown
    }

    /// How two lines compare as `sorting` asks; `nested`, caches under
    /// their browser, named as they show there.
    fn compare(
        &self,
        sorting: Sorting<SortColumn>,
        left: &Shown,
        right: &Shown,
        nested: bool,
    ) -> std::cmp::Ordering {
        let ascending = match sorting.column {
            SortColumn::Name => {
                sorting::by_name(self.name_of(left, nested), self.name_of(right, nested))
            }
            SortColumn::Entries => self.numbers_of(left).0.cmp(&self.numbers_of(right).0),
            SortColumn::Size => self.numbers_of(left).1.cmp(&self.numbers_of(right).1),
        };
        sorting.directed(ascending)
    }

    /// The label a line shows.
    fn name_of(&self, shown: &Shown, nested: bool) -> &str {
        match shown {
            Shown::Group(index) if nested => &self.groups[*index].label,
            Shown::Group(index) => &self.groups[*index].label_alone,
            Shown::Browser(browser, _) => browser.name(),
        }
    }

    /// The entries and the size a line shows (a line without numbers, as
    /// none).
    fn numbers_of(&self, shown: &Shown) -> (usize, u64) {
        match shown {
            Shown::Group(index) => self.groups[*index].numbers(),
            Shown::Browser(_, caches) => self.sizes(caches),
        }
    }

    fn group_line(&self, index: usize, hidden: bool, nested: bool) -> Line {
        Line::Group {
            index,
            checked: self.checked.contains(&index),
            hidden,
            nested,
            explained: self.explained.contains(&index),
        }
    }

    /// The groups a line of a category or a browser stands over.
    fn groups_of(&self, line: &Line) -> Vec<usize> {
        match line {
            Line::Category { category, .. } => self.groups_under(*category).collect(),
            Line::Browser { browser, .. } => self
                .groups_under(Category::Browsers)
                .filter(|index| self.browser_of(*index) == Some(*browser))
                .collect(),
            Line::Group { index, .. } => vec![*index],
        }
    }

    /// Checks or unchecks what the line `row` shows: a group, or all the
    /// groups of a category or a browser (see [`Self::toggle_groups`]).
    pub fn toggle_row(&mut self, row: usize) {
        match self.rows().get(row) {
            Some(Line::Group { index, .. }) => self.toggle_group(*index),
            Some(line) => {
                let groups = self.groups_of(line);
                self.toggle_groups(&groups);
            }
            None => tracing::warn!(row, "no line of the results to check"),
        }
    }

    /// Folds or unfolds the category or the browser of the line `row`.
    pub fn fold_row(&mut self, row: usize) {
        match self.rows().get(row) {
            Some(Line::Category { category, .. }) => {
                if !self.folded.remove(category) {
                    self.folded.insert(*category);
                }
            }
            Some(Line::Browser { browser, .. }) => {
                if !self.folded_browsers.remove(browser) {
                    self.folded_browsers.insert(*browser);
                }
            }
            Some(Line::Group { .. }) | None => {
                tracing::warn!(row, "no line of the results to fold");
            }
        }
    }

    /// Unfolds or folds the description of the group of the line `row`;
    /// what is checked never changes.
    pub fn explain_row(&mut self, row: usize) {
        let Some(Line::Group { index, .. }) = self.rows().get(row).cloned() else {
            tracing::warn!(row, "no group of the results to explain");
            return;
        };
        let explained = self.explained.insert(index);
        if !explained {
            self.explained.remove(&index);
        }
        tracing::debug!(index, explained, "description of a group");
    }

    /// Checks or unchecks a group; never one that needs the administrator
    /// and root's scan does not offer.
    fn toggle_group(&mut self, index: usize) {
        let Some(group) = self.groups.get(index) else {
            return;
        };
        if !group.is_checkable() {
            tracing::warn!(index, admin = ?group.admin, run_by = ?group.run_by, "a group out of reach cannot be checked");
            return;
        }
        if !self.checked.remove(&index) {
            self.checked.insert(index);
        }
    }

    /// Groups with one checked are unchecked whole; otherwise their
    /// preselected ones are checked, never one left to the user's choice
    /// (invariant 5): only its own checkbox checks it.
    fn toggle_groups(&mut self, groups: &[usize]) {
        let selectable = self.selectable(groups);
        if selectable.iter().any(|index| self.checked.contains(index)) {
            for index in selectable {
                self.checked.remove(&index);
            }
        } else {
            self.checked.extend(
                selectable
                    .into_iter()
                    .filter(|index| self.groups[*index].checked_by_default),
            );
        }
    }

    pub fn deselect_all(&mut self) {
        self.checked.clear();
    }

    /// The groups checked, by their index among the groups: the screen takes
    /// them part by part ([`Self::user_checked`], [`Self::admin_checked`]).
    #[must_use]
    pub const fn checked(&self) -> &BTreeSet<usize> {
        &self.checked
    }

    /// The entries and size of the groups checked.
    #[must_use]
    pub fn selected(&self) -> (usize, u64) {
        self.checked
            .iter()
            .filter_map(|index| self.groups.get(*index))
            .fold((0, 0), |(entries, bytes), group| {
                let (group_entries, group_bytes) = group.numbers();
                (entries + group_entries, bytes.saturating_add(group_bytes))
            })
    }

    /// The entries of every group held, as shown.
    #[must_use]
    pub fn entries(&self) -> usize {
        self.groups.iter().map(|group| group.numbers().0).sum()
    }

    /// The size of every group held, as shown (root's once its scan set a
    /// group, none for one only root may read until then).
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.groups
            .iter()
            .map(|group| group.numbers().1)
            .fold(0, u64::saturating_add)
    }

    /// The groups waiting for the rights: locked, and the helper's to clean.
    fn waiting(&self) -> impl Iterator<Item = &GroupFacts> {
        self.groups
            .iter()
            .filter(|group| group.admin == AdminState::Locked && group.targets.is_some())
    }

    /// How many groups wait for the rights.
    #[must_use]
    pub fn waiting_for_rights(&self) -> usize {
        self.waiting().count()
    }

    /// The targets of every group the helper may clean, unlocked or not:
    /// what root's scan is asked for, its answer setting every group.
    #[must_use]
    pub fn helper_targets(&self) -> BTreeSet<String> {
        self.groups
            .iter()
            .filter_map(|group| group.targets.clone())
            .flatten()
            .collect()
    }

    /// Locks again every group the helper may clean, unchecked: before a new
    /// scan of root's sets them, so that none stays unlocked by another one.
    pub fn relock(&mut self) {
        for (index, group) in self.groups.iter_mut().enumerate() {
            if group.targets.is_some() {
                group.admin = AdminState::Locked;
                self.checked.remove(&index);
            }
        }
    }

    /// Takes in root's scan: a group waiting for the rights whose targets
    /// are exactly those of a group root offers (`offered`: its targets,
    /// entries and bytes) is unlocked at root's numbers, never checked; one
    /// whose targets root says something about (`troubled`), or offers in
    /// another group, stays locked; the others have nothing to clean for
    /// root. Gives how many unlocked.
    pub fn unlock(
        &mut self,
        offered: &[(BTreeSet<String>, usize, u64)],
        troubled: &BTreeSet<String>,
    ) -> usize {
        let mut unlocked = 0;
        let seen: BTreeSet<&String> = offered
            .iter()
            .flat_map(|(targets, ..)| targets)
            .chain(troubled)
            .collect();
        for group in &mut self.groups {
            let Some(targets) = group.targets.as_ref() else {
                continue;
            };
            if group.admin != AdminState::Locked {
                continue;
            }
            if let Some((_, entries, bytes)) =
                offered.iter().find(|(offered, ..)| offered == targets)
            {
                group.admin = AdminState::Unlocked {
                    entries: *entries,
                    bytes: *bytes,
                };
                unlocked += 1;
            } else if targets.iter().all(|target| !seen.contains(target)) {
                group.admin = AdminState::NothingToClean;
            }
            tracing::info!(?targets, admin = ?group.admin, "group after root's scan");
        }
        unlocked
    }

    /// The groups checked that the user's own cleaning removes.
    #[must_use]
    pub fn user_checked(&self) -> BTreeSet<usize> {
        self.checked
            .iter()
            .copied()
            .filter(|index| {
                self.groups
                    .get(*index)
                    .is_some_and(|group| !group.needs_admin && group.run_by.is_none())
            })
            .collect()
    }

    /// The command the line `row` shows to copy: the one the user runs by
    /// hand for its group; none for any other line.
    #[must_use]
    pub fn command_at(&self, row: usize) -> Option<&'static str> {
        let Line::Group { index, .. } = self.rows().into_iter().nth(row)? else {
            return None;
        };
        self.group(index)?.command()
    }

    /// The socket of Docker, when its prune is checked and Docker accepts
    /// the user: never a group of the report (invariant 1).
    #[must_use]
    pub fn docker_checked(&self) -> Option<PathBuf> {
        self.checked
            .iter()
            .find_map(|index| match self.groups.get(*index)?.run_by.as_ref()? {
                RunBy::Docker(daemon) => Some(daemon),
                RunBy::User { .. } => None,
            })
            .filter(|daemon| daemon.access == Access::Allowed)
            .map(|daemon| daemon.socket.clone())
    }

    /// The groups checked that root's cleaning removes, and their targets.
    #[must_use]
    pub fn admin_checked(&self) -> (BTreeSet<usize>, BTreeSet<String>) {
        let groups: BTreeSet<usize> = self
            .checked
            .iter()
            .copied()
            .filter(|index| {
                self.groups
                    .get(*index)
                    .is_some_and(|group| group.needs_admin)
            })
            .collect();
        let targets = groups
            .iter()
            .filter_map(|index| self.groups[*index].targets.clone())
            .flatten()
            .collect();
        (groups, targets)
    }

    /// Whether a group checked is a `preselection` one: what the
    /// confirmation warns of (a cache rebuilt, the trash gone for good).
    #[must_use]
    pub fn checks_any(&self, preselection: Preselection) -> bool {
        self.checked
            .iter()
            .filter_map(|index| self.groups.get(*index))
            .any(|group| group.preselection == preselection)
    }

    /// The entries of the groups `indices`.
    #[must_use]
    pub fn entries_of(&self, indices: &BTreeSet<usize>) -> usize {
        indices
            .iter()
            .filter_map(|index| self.groups.get(*index))
            .map(|group| group.numbers().0)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use okapi_engine::{Exclusions, ScanOptions};
    use okapi_rules::Os;

    use super::*;
    use crate::cleaner::tests::{Sandbox, settle_files};

    fn group(categories: &[Category], preselected: bool, needs_admin: bool) -> GroupFacts {
        GroupFacts {
            label: String::from("group"),
            label_alone: String::from("group"),
            description: String::new(),
            browser: None,
            categories: categories.iter().copied().collect(),
            preselection: Preselection::of(preselected, !preselected, false),
            needs_admin,
            targets: None,
            admin: AdminState::Locked,
            checked_by_default: okapi_engine::checked_by_default(preselected, needs_admin),
            keys: BTreeSet::new(),
            seen: Seen::Counted {
                entries: 2,
                bytes: 10,
            },
            run_by: None,
        }
    }

    /// A group that needs the administrator, the helper's to clean through
    /// `targets`.
    fn admin(targets: &[&str], preselected: bool) -> GroupFacts {
        GroupFacts {
            targets: Some(targets.iter().map(|target| (*target).to_owned()).collect()),
            ..group(&[Category::System], preselected, true)
        }
    }

    fn set(targets: &[&str]) -> BTreeSet<String> {
        targets.iter().map(|target| (*target).to_owned()).collect()
    }

    const SNAP: &str = "/var/lib/snapd/cache";

    /// A group only root may read, through `target`, its rule preselected.
    fn unseen(target: &str) -> GroupFacts {
        GroupFacts {
            seen: Seen::Unreadable,
            ..admin(&[target], true)
        }
    }

    /// One group of the user's, one only root may read: root's scan sets it
    /// as it sets any other, and it never shows numbers of its own.
    #[test]
    fn a_group_only_root_may_read_is_set_by_roots_scan_alone() {
        let mut results = Results::new(
            vec![group(&[Category::System], true, false), unseen(SNAP)],
            BTreeSet::from([Category::System]),
        );
        assert_eq!(
            results.checked(),
            &BTreeSet::from([0]),
            "never checked (invariant 5)"
        );
        assert_eq!(results.waiting_for_rights(), 1);
        assert_eq!(results.helper_targets(), set(&[SNAP]));
        assert_eq!(results.group(1).unwrap().numbers(), (0, 0));
        assert_eq!(results.bytes(), 10);

        results.unlock(&[(set(&[SNAP]), 4, 3_000)], &BTreeSet::new());
        assert_eq!(
            results.group(1).unwrap().admin,
            AdminState::Unlocked {
                entries: 4,
                bytes: 3_000
            }
        );
        assert_eq!(results.bytes(), 3_010, "root's numbers with the user's");
        assert_eq!(
            results.checked(),
            &BTreeSet::from([0]),
            "unlocked, unchecked"
        );

        results.relock();
        assert_eq!(results.group(1).unwrap().admin, AdminState::Locked);
        assert_eq!(
            results.group(1).unwrap().numbers(),
            (0, 0),
            "root's gone with the rights"
        );
        results.unlock(&[], &BTreeSet::new());
        assert_eq!(
            results.group(1).unwrap().admin,
            AdminState::NothingToClean,
            "root offers nothing of it"
        );
    }

    #[test]
    fn the_size_found_adds_what_is_shown_without_overflowing() {
        let big = GroupFacts {
            seen: Seen::Counted {
                entries: 1,
                bytes: u64::MAX,
            },
            ..group(&[Category::System], true, false)
        };
        let results = Results::new(
            vec![group(&[Category::System], true, false), big, unseen(SNAP)],
            BTreeSet::from([Category::System]),
        );
        assert_eq!(results.bytes(), u64::MAX);
        assert_eq!(results.entries(), 3);
    }

    /// Two groups of two targets and of one, one root says something about,
    /// one out of the helper's reach, and one of the user's.
    fn waiting() -> Results {
        Results::new(
            vec![
                admin(&["/var/crash", "/var/dumps"], true),
                admin(&["/var/cache/apt/archives"], true),
                admin(&["/var/tmp/x"], true),
                admin(&["/var/log/apt"], false),
                group(&[Category::System], true, true),
                group(&[Category::System], true, false),
            ],
            BTreeSet::from([Category::System]),
        )
    }

    #[test]
    fn only_the_groups_the_helper_cleans_wait_for_the_rights() {
        let results = waiting();
        assert_eq!(results.waiting_for_rights(), 4);
        assert_eq!(
            results.helper_targets(),
            set(&[
                "/var/cache/apt/archives",
                "/var/crash",
                "/var/dumps",
                "/var/log/apt",
                "/var/tmp/x"
            ])
        );
        assert_eq!(
            results.checked(),
            &BTreeSet::from([5]),
            "never an administrator's"
        );
    }

    #[test]
    fn roots_scan_unlocks_exactly_the_groups_it_offers() {
        let mut results = waiting();
        let offered = [
            (set(&["/var/crash", "/var/dumps"]), 7, 700),
            // One target of the two-target group alone: no group of ours.
            (set(&["/var/crash"]), 1, 1),
            (set(&["/var/log/apt"]), 3, 30),
        ];
        assert_eq!(results.unlock(&offered, &set(&["/var/tmp/x"])), 2);
        let admin_of = |index: usize| results.group(index).unwrap().admin;
        assert_eq!(
            admin_of(0),
            AdminState::Unlocked {
                entries: 7,
                bytes: 700
            },
            "at root's numbers"
        );
        assert_eq!(
            admin_of(1),
            AdminState::NothingToClean,
            "root offers nothing of it"
        );
        assert_eq!(results.group(1).unwrap().numbers(), (0, 0), "nor shows any");
        assert_eq!(
            admin_of(2),
            AdminState::Locked,
            "root says something about it"
        );
        assert!(matches!(admin_of(3), AdminState::Unlocked { .. }));
        assert_eq!(admin_of(4), AdminState::Locked, "out of the helper's reach");
        assert_eq!(results.group(0).unwrap().numbers(), (7, 700), "shown");
        assert_eq!(
            results.checked(),
            &BTreeSet::from([5]),
            "unlocked, never checked (invariant 5)"
        );
        assert_eq!(results.waiting_for_rights(), 1);
    }

    /// A new scan of root's sets every group again: none stays unlocked, or
    /// checked, by the one before (its age and exclusions are gone).
    #[test]
    fn a_new_scan_of_roots_sets_every_group_again() {
        let mut results = waiting();
        results.unlock(&[(set(&["/var/log/apt"]), 3, 30)], &BTreeSet::new());
        let row = results
            .rows()
            .iter()
            .position(|line| matches!(line, Line::Group { index: 3, .. }))
            .unwrap();
        results.toggle_row(row);
        assert_eq!(results.admin_checked().0, BTreeSet::from([3]));
        let Seen::Counted { entries, bytes } = results.group(3).unwrap().seen else {
            panic!("a group the user's scan counted");
        };
        let own = (entries, bytes);
        assert_ne!(results.group(3).unwrap().numbers(), own);
        results.relock();
        assert_eq!(
            results.group(3).unwrap().numbers(),
            own,
            "root's numbers gone with the rights"
        );
        assert_eq!(
            results.waiting_for_rights(),
            4,
            "nothing left to another scan"
        );
        assert!(results.admin_checked().0.is_empty(), "unchecked with it");
        assert_eq!(results.checked(), &BTreeSet::from([5]), "the user's stay");
        // A target root offers within another group is not nothing to clean.
        results.unlock(&[(set(&["/var/crash"]), 1, 1)], &BTreeSet::new());
        assert_eq!(results.group(0).unwrap().admin, AdminState::Locked);
    }

    #[test]
    fn an_unlocked_group_is_checked_by_its_own_box_alone() {
        let mut results = waiting();
        results.unlock(&[(set(&["/var/log/apt"]), 3, 30)], &BTreeSet::new());
        let row_of = |results: &Results, wanted: usize| {
            results
                .rows()
                .iter()
                .position(|line| matches!(line, Line::Group { index, .. } if *index == wanted))
                .unwrap()
        };
        // The category's box: unchecks the user's group, never checks the
        // administrator's, which is no preselection.
        results.toggle_row(0);
        results.toggle_row(0);
        assert_eq!(results.checked(), &BTreeSet::from([5]));
        let row = row_of(&results, 3);
        results.toggle_row(row);
        assert_eq!(results.checked(), &BTreeSet::from([3, 5]));
        assert_eq!(results.user_checked(), BTreeSet::from([5]));
        assert_eq!(
            results.admin_checked(),
            (BTreeSet::from([3]), set(&["/var/log/apt"]))
        );
        assert_eq!(results.selected(), (5, 40), "root's numbers counted");
        // Now checked, the category's box unchecks it too.
        results.toggle_row(0);
        assert!(results.checked().is_empty());
        let locked = row_of(&results, 1);
        results.toggle_row(locked);
        assert!(results.checked().is_empty(), "a locked group never checks");
    }

    /// One category: a preselected group, one left to choose, one that needs
    /// the administrator though preselected.
    fn mixed() -> Results {
        Results::new(
            vec![
                group(&[Category::Apps], true, false),
                group(&[Category::Apps], false, false),
                group(&[Category::Apps], true, true),
            ],
            BTreeSet::from([Category::Apps]),
        )
    }

    fn category_row(results: &Results) -> (CheckState, bool) {
        match results.rows().first() {
            Some(Line::Category { state, enabled, .. }) => (*state, *enabled),
            other => panic!("expected the category first: {other:?}"),
        }
    }

    #[test]
    fn the_trash_is_left_to_the_user_whatever_else_its_rules_say() {
        for (preselected, cache_reset) in [(true, false), (false, true), (false, false)] {
            assert_eq!(
                Preselection::of(preselected, cache_reset, true),
                Preselection::GoneForGood,
                "{preselected} {cache_reset}"
            );
        }
        assert!(!Preselection::GoneForGood.is_preselected());
        assert_eq!(
            Preselection::of(true, false, false),
            Preselection::Preselected
        );
        assert_eq!(
            Preselection::of(false, false, false),
            Preselection::ToChoose
        );
    }

    #[test]
    fn only_the_preselected_groups_start_checked() {
        let results = mixed();
        assert_eq!(*results.checked(), BTreeSet::from([0]));
        assert_eq!(
            category_row(&results),
            (CheckState::Partial, true),
            "the one left to choose is unchecked"
        );
        assert_eq!(results.selected(), (2, 10));
        assert_eq!(results.entries(), 6);
    }

    #[test]
    fn a_category_unchecks_whole_then_checks_only_its_preselected_groups() {
        let mut results = mixed();
        results.toggle_group(1);
        assert_eq!(
            category_row(&results).0,
            CheckState::Checked,
            "all selectable"
        );
        results.toggle_row(0);
        assert!(results.checked().is_empty());
        assert_eq!(category_row(&results).0, CheckState::Unchecked);
        results.toggle_row(0);
        assert_eq!(
            *results.checked(),
            BTreeSet::from([0]),
            "never the one left to choose, never the administrator's"
        );
        results.toggle_group(1);
        assert_eq!(category_row(&results).0, CheckState::Checked);
        results.toggle_group(0);
        assert_eq!(category_row(&results).0, CheckState::Partial);
    }

    /// Docker's prune on its socket, Docker accepting the user or not.
    fn docker_line(access: Access) -> GroupFacts {
        GroupFacts {
            preselection: Preselection::ToChoose,
            checked_by_default: false,
            seen: Seen::Operation,
            run_by: Some(RunBy::Docker(DaemonOperation {
                socket: PathBuf::from("/run/docker.sock"),
                access,
            })),
            ..group(&[Category::Apps], false, false)
        }
    }

    /// uv's prune, the user's to run.
    fn by_hand_line() -> GroupFacts {
        GroupFacts {
            preselection: Preselection::ToChoose,
            checked_by_default: false,
            seen: Seen::Operation,
            run_by: Some(RunBy::User { command: UV_PRUNE }),
            ..group(&[Category::Apps], false, false)
        }
    }

    /// A line the user runs by hand is never checked, by no box, not even
    /// when said checked by default (invariant 5), and never a group to
    /// clean nor Docker's prune.
    #[test]
    fn a_line_the_user_runs_by_hand_is_never_checked() {
        let mut results = Results::new(
            vec![
                group(&[Category::Apps], true, false),
                by_hand_line(),
                docker_line(Access::Allowed),
                GroupFacts {
                    checked_by_default: true,
                    ..by_hand_line()
                },
            ],
            BTreeSet::from([Category::Apps]),
        );
        assert_eq!(
            results.checked(),
            &BTreeSet::from([0]),
            "not even one said checked by default"
        );
        results.toggle_group(1);
        results.toggle_row(0);
        results.toggle_row(0);
        assert!(!results.checked().contains(&1));
        assert!(!results.checked().contains(&3));
        results.toggle_group(2);
        assert_eq!(results.user_checked(), BTreeSet::from([0]));
        assert!(results.admin_checked().0.is_empty());
        assert_eq!(
            results.docker_checked(),
            Some(PathBuf::from("/run/docker.sock")),
            "Docker's alone"
        );
    }

    /// The command a line names, by its row (what the trace of its Copy
    /// button says): its own, never another's, none for a line that shows
    /// none. What reaches the system's clipboard is seen on the device only.
    #[test]
    fn each_line_names_its_own_command() {
        let results = Results::new(
            vec![
                group(&[Category::Apps], true, false),
                by_hand_line(),
                docker_line(Access::Allowed),
                GroupFacts {
                    run_by: Some(RunBy::User {
                        command: PNPM_PRUNE,
                    }),
                    ..by_hand_line()
                },
            ],
            BTreeSet::from([Category::Apps]),
        );
        // The category's row first, then its groups in order.
        assert_eq!(results.command_at(2), Some("uv cache prune"));
        assert_eq!(results.command_at(4), Some("pnpm store prune"));
        for row in [0, 1, 3, 5] {
            assert_eq!(results.command_at(row), None, "row {row}");
        }
    }

    #[test]
    fn only_uv_and_pnpm_are_run_by_hand() {
        assert_eq!(
            by_hand_command(CleanupAction::UvPrune),
            Some("uv cache prune")
        );
        assert_eq!(
            by_hand_command(CleanupAction::PnpmPrune),
            Some("pnpm store prune")
        );
        for action in [
            CleanupAction::JournalVacuum,
            CleanupAction::DockerBuildPrune,
            CleanupAction::WindowsComponents,
            CleanupAction::DeliveryOptimization,
        ] {
            assert_eq!(by_hand_command(action), None, "{action:?}");
        }
    }

    /// Docker's line is never a group of the report (invariant 1), never
    /// checked but by its own box (invariant 5), and only when Docker
    /// accepts the user.
    #[test]
    fn dockers_line_is_never_a_group_to_clean_nor_checked_but_by_its_box() {
        let mut results = Results::new(
            vec![
                group(&[Category::Apps], true, false),
                group(&[Category::Apps], false, false),
                docker_line(Access::Allowed),
            ],
            BTreeSet::from([Category::Apps]),
        );
        assert_eq!(results.checked(), &BTreeSet::from([0]));
        results.toggle_row(0);
        results.toggle_row(0);
        assert!(
            !results.checked().contains(&2),
            "the category's box checks only what is preselected"
        );
        assert_eq!(results.docker_checked(), None);
        results.toggle_group(2);
        assert_eq!(
            results.user_checked(),
            BTreeSet::from([0]),
            "never an identifier of the report"
        );
        assert!(results.admin_checked().0.is_empty());
        assert_eq!(
            results.docker_checked(),
            Some(PathBuf::from("/run/docker.sock"))
        );
        results.deselect_all();
        assert_eq!(results.docker_checked(), None);

        let mut refused = Results::new(
            vec![docker_line(Access::NotAllowed)],
            BTreeSet::from([Category::Apps]),
        );
        refused.toggle_group(0);
        refused.toggle_row(0);
        assert!(refused.checked().is_empty(), "Docker refuses the user");
        assert_eq!(refused.docker_checked(), None);
    }

    #[test]
    fn an_administrators_group_is_never_checked() {
        let mut results = mixed();
        results.toggle_group(2);
        assert!(!results.checked().contains(&2));
    }

    /// The confirmation warns of a cache reset or of the trash only once
    /// one is checked, whatever else is.
    #[test]
    fn a_risk_is_told_only_of_a_group_checked() {
        let trash = GroupFacts {
            preselection: Preselection::GoneForGood,
            ..group(&[Category::System], false, false)
        };
        let mut results = Results::new(
            vec![
                group(&[Category::System], true, false),
                group(&[Category::Gpu], false, false),
                trash,
            ],
            BTreeSet::from([Category::System, Category::Gpu]),
        );
        assert!(!results.checks_any(Preselection::CacheReset));
        assert!(!results.checks_any(Preselection::GoneForGood));
        results.toggle_group(1);
        assert!(results.checks_any(Preselection::CacheReset));
        assert!(!results.checks_any(Preselection::GoneForGood));
        results.toggle_group(2);
        assert!(results.checks_any(Preselection::GoneForGood));
    }

    #[test]
    fn a_category_without_a_preselected_group_has_nothing_to_check() {
        let mut results = Results::new(
            vec![group(&[Category::Gpu], false, false)],
            BTreeSet::from([Category::Gpu]),
        );
        assert_eq!(category_row(&results), (CheckState::Unchecked, false));
        results.toggle_row(0);
        assert!(results.checked().is_empty());
        results.toggle_group(0);
        assert_eq!(category_row(&results), (CheckState::Checked, true));
    }

    #[test]
    fn a_shared_group_is_shown_once_under_a_category_chosen() {
        let shared = group(&[Category::Apps, Category::Gpu], false, false);
        let results = Results::new(
            vec![group(&[Category::System], true, false), shared],
            BTreeSet::from([Category::System, Category::Gpu]),
        );
        let categories: Vec<_> = results
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Line::Category { category, .. } => Some(category),
                Line::Browser { .. } | Line::Group { .. } => None,
            })
            .collect();
        assert_eq!(
            categories,
            [Category::System, Category::Gpu],
            "never under Applications, which was not chosen"
        );
    }

    #[test]
    fn folding_hides_the_groups_without_changing_the_rows() {
        let mut results = mixed();
        let before = results.rows().len();
        results.fold_row(0);
        let rows = results.rows();
        assert_eq!(rows.len(), before);
        assert!(
            rows.iter()
                .all(|row| !matches!(row, Line::Group { hidden: false, .. }))
        );
        results.deselect_all();
        assert!(results.checked().is_empty());
    }

    /// The groups whose line shows their description unfolded.
    fn explained(results: &Results) -> Vec<usize> {
        results
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Line::Group {
                    index,
                    explained: true,
                    ..
                } => Some(index),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_group_s_description_says_each_rule_in_the_language_shown() {
        let english = |text: &str| Label::try_from(text.to_owned()).unwrap();
        let pip = english("pip downloaded wheel and source distribution cache");
        let temporary =
            english("Temporary files created by applications and the current user session");
        assert_eq!(
            described(Language::French, &[temporary, pip.clone()]),
            "Fichiers temporaires créés par les applications et par votre session.\n\n\
             Paquets wheel et archives de sources téléchargés par pip."
        );
        assert_eq!(
            described(Language::English, std::slice::from_ref(&pip)),
            pip.as_str(),
            "the English as the rules write it"
        );
        assert_eq!(described(Language::French, &[]), "", "none says");
    }

    #[test]
    fn a_description_unfolds_on_its_own_line_and_checks_nothing() {
        let mut results = mixed();
        assert!(explained(&results).is_empty(), "nothing unfolded at first");
        let checked = results.checked().clone();
        results.explain_row(2);
        assert_eq!(explained(&results), [1], "the group of that line only");
        assert_eq!(
            results.checked(),
            &checked,
            "a group left to choose stays unchecked"
        );
        results.explain_row(0);
        assert_eq!(explained(&results), [1], "a category has no description");
        results.fold_row(0);
        results.fold_row(0);
        assert_eq!(explained(&results), [1], "kept across a fold");
        results.explain_row(2);
        assert!(explained(&results).is_empty(), "folded again");
        assert_eq!(results.checked(), &checked);
    }

    fn cache(browser: BrowserKind, preselected: bool) -> GroupFacts {
        GroupFacts {
            browser: Some(browser),
            ..group(&[Category::Browsers], preselected, false)
        }
    }

    /// Chrome's cache (preselected) and code cache (left to choose), Edge's
    /// cache, and an application's group.
    fn browsers() -> Results {
        Results::new(
            vec![
                cache(
                    BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome),
                    true,
                ),
                cache(
                    BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome),
                    false,
                ),
                cache(
                    BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Edge),
                    true,
                ),
                group(&[Category::Apps], true, false),
            ],
            BTreeSet::from([Category::Browsers, Category::Apps]),
        )
    }

    /// Each line, shortly: `C` a category, `B` a browser, `G` a group
    /// (`g` nested), `-` when hidden.
    fn shape(results: &Results) -> String {
        results
            .rows()
            .iter()
            .map(|row| match row {
                Line::Category { .. } => "C",
                Line::Browser { hidden: false, .. } => "B",
                Line::Browser { hidden: true, .. } | Line::Group { hidden: true, .. } => "-",
                Line::Group { nested: true, .. } => "g",
                Line::Group { nested: false, .. } => "G",
            })
            .collect()
    }

    #[test]
    fn a_browser_s_caches_are_under_its_line() {
        let mut results = browsers();
        assert_eq!(shape(&results), "CBggBgCG");
        assert!(matches!(
            results.rows()[1],
            Line::Browser {
                browser: BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome),
                state: CheckState::Partial,
                entries: 4,
                bytes: 20,
                ..
            }
        ));
        results.fold_row(1);
        assert_eq!(shape(&results), "CB--BgCG", "Chrome folded");
        results.fold_row(0);
        assert_eq!(shape(&results), "C-----CG", "the category folded");
        results.fold_row(0);
        assert_eq!(shape(&results), "CB--BgCG", "Chrome still folded");
    }

    #[test]
    fn a_browser_s_checkbox_never_checks_a_cache_left_to_choose() {
        let mut results = browsers();
        results.toggle_row(1);
        assert_eq!(
            *results.checked(),
            BTreeSet::from([2, 3]),
            "Chrome unchecked whole, Edge and the application untouched"
        );
        results.toggle_row(1);
        assert_eq!(
            *results.checked(),
            BTreeSet::from([0, 2, 3]),
            "never the code cache (invariant 5)"
        );
        results.toggle_row(3);
        assert!(results.checked().contains(&1), "its own checkbox checks it");
    }

    #[test]
    fn a_browser_s_cache_shown_elsewhere_is_a_plain_group() {
        let shared = GroupFacts {
            categories: BTreeSet::from([Category::Apps, Category::Browsers]),
            ..cache(
                BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome),
                true,
            )
        };
        let results = Results::new(vec![shared], BTreeSet::from([Category::Apps]));
        assert_eq!(shape(&results), "CG", "under Applications, no browser line");
    }

    fn keys(names: &[&str]) -> BTreeSet<OriginKey> {
        names
            .iter()
            .map(|name| vec!["app".to_owned(), (*name).to_owned()])
            .collect()
    }

    /// A group checked by default, its choice kept by the rules `names`.
    fn kept(names: &[&str]) -> GroupFacts {
        GroupFacts {
            keys: keys(names),
            ..group(&[Category::Apps], true, false)
        }
    }

    /// Two groups kept by their rules (one of two), one left to choose and
    /// one of the administrator's, whose keys are never kept (D-13).
    fn remembered() -> Results {
        Results::new(
            vec![
                kept(&["pip"]),
                kept(&["npm", "yarn"]),
                GroupFacts {
                    keys: keys(&["mesa"]),
                    ..group(&[Category::Apps], false, false)
                },
                GroupFacts {
                    keys: keys(&["crash"]),
                    ..group(&[Category::Apps], true, true)
                },
            ],
            BTreeSet::from([Category::Apps]),
        )
    }

    #[test]
    fn a_choice_kept_only_ever_unchecks() {
        let everything = keys(&["pip", "npm", "yarn", "mesa", "crash", "gone"]);
        assert!(remembered().unchecking(&everything).checked().is_empty());
        for one_rule in ["npm", "yarn"] {
            assert_eq!(
                *remembered().unchecking(&keys(&[one_rule])).checked(),
                BTreeSet::from([0]),
                "one rule of a group is enough: {one_rule}"
            );
        }
        assert_eq!(
            *remembered().unchecking(&BTreeSet::new()).checked(),
            BTreeSet::from([0, 1]),
            "never a group left to choose nor the administrator's"
        );
    }

    #[test]
    fn a_change_is_kept_even_when_the_last_group_changes_nothing() {
        let mut unchecked = keys(&["pip"]);
        let mut results = remembered().unchecking(&unchecked);
        results.deselect_all();
        assert!(
            toggled(&mut results, 0, &mut unchecked),
            "pip checked again by its category, npm with nothing to forget"
        );
        assert!(unchecked.is_empty());
    }

    /// Toggles the line `row` and keeps the change in `unchecked`: whether
    /// it changed.
    fn toggled(results: &mut Results, row: usize, unchecked: &mut BTreeSet<OriginKey>) -> bool {
        let before = results.checked().clone();
        results.toggle_row(row);
        results.remember(&before, unchecked)
    }

    #[test]
    fn only_the_boxes_the_user_changed_are_kept() {
        let mut results = remembered().unchecking(&keys(&["gone"]));
        let mut unchecked = keys(&["gone"]);
        // Rows: the category, then the groups in order.
        assert!(toggled(&mut results, 2, &mut unchecked), "npm unchecked");
        assert!(
            !toggled(&mut results, 3, &mut unchecked),
            "left to choose, checked: nothing kept"
        );
        assert!(!toggled(&mut results, 3, &mut unchecked), "and unchecked");
        assert_eq!(unchecked, keys(&["gone", "npm", "yarn"]));
        assert!(
            toggled(&mut results, 2, &mut unchecked),
            "npm checked again"
        );
        assert_eq!(unchecked, keys(&["gone"]), "a rule absent stays");
        let before = results.checked().clone();
        results.fold_row(0);
        assert!(
            !results.remember(&before, &mut unchecked),
            "a fold changes no box"
        );
        results.deselect_all();
        assert_eq!(unchecked, keys(&["gone"]), "for this analysis only");
        assert!(
            !toggled(&mut results, 2, &mut unchecked),
            "npm checked again: nothing to forget, and pip, unchecked by the deselection, not kept"
        );
        assert_eq!(unchecked, keys(&["gone"]));
        assert!(
            toggled(&mut results, 0, &mut unchecked),
            "the category unchecks npm: kept, pip already unchecked is not"
        );
        assert_eq!(unchecked, keys(&["gone", "npm", "yarn"]));
        assert!(
            toggled(&mut results, 0, &mut unchecked),
            "the category checks its groups by default again"
        );
        assert_eq!(*results.checked(), BTreeSet::from([0, 1]));
        assert_eq!(unchecked, keys(&["gone"]));
    }

    /// A group of `category` labelled `label`, of `entries` and `bytes`,
    /// left to choose.
    fn counted(category: Category, label: &str, entries: usize, bytes: u64) -> GroupFacts {
        GroupFacts {
            label: label.to_owned(),
            label_alone: label.to_owned(),
            seen: Seen::Counted { entries, bytes },
            ..group(&[category], false, false)
        }
    }

    const CHROME: BrowserKind = BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome);
    const EDGE: BrowserKind = BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Edge);

    /// Groups whose orders by label, entries and size all differ, two of
    /// the system's of equal entries, and uv's line; the caches of two
    /// browsers and a group of their own under the browsers; one of the
    /// applications'.
    fn to_sort() -> Results {
        // Under its browser a cache is named by `label`, elsewhere by
        // `label_alone`: in another order.
        let cache = |browser, label: &str, alone: &str, entries, bytes| GroupFacts {
            browser: Some(browser),
            label_alone: alone.to_owned(),
            ..counted(Category::Browsers, label, entries, bytes)
        };
        Results::new(
            vec![
                counted(Category::System, "Beta", 5, 30),
                counted(Category::System, "alpha", 9, 10),
                counted(Category::System, "gamma", 5, 20),
                cache(CHROME, "Code cache", "a", 2, 10),
                cache(CHROME, "Cache", "b", 4, 40),
                cache(EDGE, "Cache", "c", 1, 5),
                counted(Category::Browsers, "Zoom", 3, 45),
                counted(Category::Apps, "app", 1, 1),
                GroupFacts {
                    categories: BTreeSet::from([Category::System]),
                    ..by_hand_line()
                },
            ],
            BTreeSet::from([Category::System, Category::Browsers, Category::Apps]),
        )
    }

    /// Each line, shortly: a category by its name, a browser `chrome` or
    /// `edge`, a group by its index.
    fn order(results: &Results) -> Vec<String> {
        results
            .rows()
            .iter()
            .map(|row| match row {
                Line::Category { category, .. } => format!("{category:?}"),
                Line::Browser { browser, .. } if *browser == CHROME => "chrome".to_owned(),
                Line::Browser { .. } => "edge".to_owned(),
                Line::Group { index, .. } => index.to_string(),
            })
            .collect()
    }

    #[test]
    fn the_groups_sort_within_their_category_and_caches_within_their_browser() {
        let mut results = to_sort();
        let rules = [
            "System", "0", "1", "2", "8", "Browsers", "chrome", "3", "4", "edge", "5", "6", "Apps",
            "7",
        ];
        assert_eq!(order(&results), rules, "in the order of the rules");
        assert_eq!(results.sorting(), None);
        results.sort_by(SortColumn::Size);
        assert_eq!(
            order(&results),
            [
                "System", "0", "2", "1", "8", "Browsers", "chrome", "4", "3", "6", "edge", "5",
                "Apps", "7"
            ],
            "the largest first, a browser by its caches together"
        );
        results.sort_by(SortColumn::Size);
        assert_eq!(
            order(&results),
            [
                "System", "8", "1", "2", "0", "Browsers", "edge", "5", "6", "chrome", "3", "4",
                "Apps", "7"
            ],
            "the smallest first"
        );
        // Between equal entries, the order of the rules whichever way.
        results.sort_by(SortColumn::Entries);
        assert_eq!(
            order(&results)[..5],
            ["System", "1", "0", "2", "8"],
            "the most first"
        );
        results.sort_by(SortColumn::Entries);
        assert_eq!(order(&results)[..5], ["System", "8", "0", "2", "1"]);
        results.sort_by(SortColumn::Name);
        assert_eq!(
            results.sorting(),
            Some(Sorting {
                column: SortColumn::Name,
                descending: false
            })
        );
        // From A whatever the case; the browsers by their name among the
        // groups, their caches by their label under them.
        let mut browsers = [
            ("chrome", CHROME.name()),
            ("edge", EDGE.name()),
            ("6", "Zoom"),
        ];
        browsers.sort_by(|left, right| sorting::by_name(left.1, right.1));
        let under_browsers = |by_name: &[String]| -> Vec<String> {
            by_name
                .iter()
                .filter(|line| ["chrome", "edge", "6"].contains(&line.as_str()))
                .cloned()
                .collect()
        };
        let by_name = order(&results);
        assert_eq!(by_name[1..5], ["1", "0", "2", "8"]);
        assert_eq!(under_browsers(&by_name), browsers.map(|(line, _)| line));
        let chrome = by_name.iter().position(|line| line == "chrome").unwrap();
        assert_eq!(by_name[chrome + 1..chrome + 3], ["4", "3"]);
        results.sort_by(SortColumn::Name);
        let from_z = order(&results);
        assert_eq!(from_z[1..5], ["8", "2", "0", "1"]);
        browsers.reverse();
        assert_eq!(under_browsers(&from_z), browsers.map(|(line, _)| line));
        let chrome = from_z.iter().position(|line| line == "chrome").unwrap();
        assert_eq!(from_z[chrome + 1..chrome + 3], ["3", "4"]);
    }

    #[test]
    fn a_cache_shown_out_of_the_browsers_sorts_by_the_label_it_shows_there() {
        let alone = GroupFacts {
            browser: Some(CHROME),
            label_alone: "zz".to_owned(),
            ..counted(Category::System, "aa", 1, 1)
        };
        let mut results = Results::new(
            vec![alone, counted(Category::System, "mm", 1, 1)],
            BTreeSet::from([Category::System]),
        );
        results.sort_by(SortColumn::Name);
        assert_eq!(order(&results), ["System", "1", "0"]);
        results.sort_by(SortColumn::Name);
        assert_eq!(order(&results), ["System", "0", "1"]);
    }

    #[test]
    fn a_line_sorted_names_the_group_it_shows() {
        let mut results = to_sort();
        results.toggle_row(1);
        let checked = results.checked().clone();
        // Sorting checks nothing, nor unchecks (invariant 5).
        for column in [SortColumn::Name, SortColumn::Entries, SortColumn::Size] {
            results.sort_by(column);
            results.sort_by(column);
            assert_eq!(*results.checked(), checked, "{column:?}");
        }
        // The smallest first: line 1 shows uv's line (8), line 4 Beta (0),
        // line 6 Edge; in the order of the rules, Beta, uv's line, Chrome.
        assert_eq!(checked, BTreeSet::from([0]));
        assert_eq!(results.command_at(1), Some(UV_PRUNE));
        assert_eq!(results.command_at(4), None);
        results.toggle_row(4);
        assert!(results.checked().is_empty(), "Beta unchecked");
        results.explain_row(1);
        assert_eq!(results.explained, BTreeSet::from([8]));
        results.fold_row(6);
        assert_eq!(results.folded_browsers, BTreeSet::from([EDGE]));
    }

    const DAY: Duration = Duration::from_hours(24);

    /// The description of the trash's line in French, its one entry long
    /// there, scanned with the user's minimum age `min_age`.
    fn trash_description(min_age: Duration) -> String {
        let sandbox = Sandbox::new();
        sandbox.file("home/.local/share/Trash/files/old");
        let information = sandbox.file("home/.local/share/Trash/info/old.trashinfo");
        fs::write(
            information,
            "[Trash Info]\nPath=/home/a/old\nDeletionDate=2020-01-01T00:00:00\n",
        )
        .unwrap();
        settle_files();
        // Far enough ahead for the inode date of what was just written.
        let now = SystemTime::now() + 100 * DAY;
        let options = ScanOptions::new(now, min_age, Exclusions::new(Sandbox::excluded()).unwrap())
            .with_categories(BTreeSet::from([Category::System]));
        let rules = RuleSet::embedded(Os::Linux).unwrap();
        let report = okapi_engine::scan(&rules, &sandbox.variables(), &options);
        let trash = report
            .groups()
            .iter()
            .find(|group| group.is_trash())
            .unwrap();
        GroupFacts::of(
            trash,
            Language::French,
            &BTreeMap::new(),
            None,
            options.now(),
        )
        .description
    }

    #[test]
    fn the_trash_of_a_volume_is_named_after_it() {
        for (language, mount_point, expected) in [
            (
                Language::French,
                "/run/media/ana/KINGSTON",
                "Corbeille (KINGSTON)",
            ),
            (Language::English, "/media/KINGSTON", "Trash (KINGSTON)"),
            (Language::French, "/mnt/data", "Corbeille (/mnt/data)"),
        ] {
            assert_eq!(
                labels(language, "Trash", None, Some(Path::new(mount_point))),
                (expected.to_owned(), expected.to_owned())
            );
        }
        let own = labels(Language::French, "Trash", None, None);
        assert_eq!(own, ("Corbeille".to_owned(), "Corbeille".to_owned()));
    }

    #[test]
    fn the_trash_s_description_says_its_rule_s_age() {
        let description = trash_description(Duration::from_hours(1));
        assert!(
            description.contains("depuis plus de 30 jours"),
            "{description}"
        );
    }

    #[test]
    fn the_trash_s_description_says_the_user_s_greater_age() {
        let description = trash_description(45 * DAY + Duration::from_hours(12));
        assert!(
            description.contains("depuis plus de 45 jours"),
            "in whole days: {description}"
        );
    }
}
