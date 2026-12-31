use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use okapi_platform::{FileIdentity, LockKind};
use okapi_rules::{
    BrowserKind, CleanTarget, Label, RelativePath, RuleId, TemplateError, TemplatePath, Variable,
};

use crate::custom::{CustomFolder, CustomFolderRefusal};
use crate::maintenance::MaintenanceFound;
use crate::preconditions::Stop;
use crate::walk::{Found, HoldBack};

/// What an offered entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryKind {
    File,
    /// A whole directory.
    Directory,
    /// A symbolic link itself, never what it points to: in a trash alone.
    Link,
}

/// A walking limit that held entries back below a root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Limit {
    /// Too many directory levels.
    Depth,
    /// Too many entries visited.
    Entries,
}

/// The application rule file a rule comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppFile {
    Apps,
    Gaming,
    GpuCache,
}

/// A rule's name in what the user's choices keep: see [`Origin::key`].
pub type OriginKey = Vec<String>;

/// The rule a group of entries comes from, never an index (which a rule
/// update would shift); what the user's choices keep of it is [`Origin::key`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// A directory of `system.json`.
    SystemTarget {
        subcategory: Label,
        path: TemplatePath,
    },
    /// A single file of `system.json`.
    SystemFile {
        subcategory: Label,
        path: TemplatePath,
    },
    /// A rule of `apps.json`, `gaming.json` or `gpu-cache.json`.
    App { file: AppFile, id: RuleId },
    /// A cache directory of a browser, in every profile: never the profile,
    /// which is no stable key.
    Browser {
        browser: BrowserKind,
        directory: RelativePath,
    },
    /// A folder the user chose to have emptied.
    Custom { folder: CustomFolder },
    /// The user's trash on the volume mounted at `mount_point`, named as the
    /// rule of the home folder's.
    VolumeTrash {
        subcategory: Label,
        mount_point: PathBuf,
    },
}

impl Origin {
    /// The origin of `target`, keyed by the path it deletes or maintains.
    #[must_use]
    pub fn of_target(target: &CleanTarget) -> Self {
        Self::SystemTarget {
            subcategory: target.subcategory().clone(),
            path: target.template_path().clone(),
        }
    }

    /// Its name in what the user's choices keep, from the rules' own texts
    /// (never a translation nor an index): its kind, then what tells it
    /// apart. An application's identifier is unique across its files, so a
    /// rule moved from one to another keeps its key. A folder the user chose
    /// is named by its path as written.
    #[must_use]
    pub fn key(&self) -> OriginKey {
        match self {
            Self::SystemTarget { subcategory, path } => {
                vec![
                    "systemTarget".to_owned(),
                    subcategory.to_string(),
                    path.to_string(),
                ]
            }
            Self::SystemFile { subcategory, path } => {
                vec![
                    "systemFile".to_owned(),
                    subcategory.to_string(),
                    path.to_string(),
                ]
            }
            Self::App { id, .. } => vec!["app".to_owned(), id.to_string()],
            Self::Browser { browser, directory } => vec![
                "browser".to_owned(),
                browser.key().to_owned(),
                directory.to_string(),
            ],
            Self::Custom { folder } => vec![
                "custom".to_owned(),
                folder.path().to_string_lossy().into_owned(),
            ],
            Self::VolumeTrash { mount_point, .. } => vec![
                "volumeTrash".to_owned(),
                mount_point.to_string_lossy().into_owned(),
            ],
        }
    }

    /// The family of rules it belongs to.
    #[must_use]
    pub const fn category(&self) -> Category {
        match self {
            Self::SystemTarget { .. } | Self::SystemFile { .. } | Self::VolumeTrash { .. } => {
                Category::System
            }
            Self::App { file, .. } => Category::of_file(*file),
            Self::Browser { .. } => Category::Browsers,
            Self::Custom { .. } => Category::Custom,
        }
    }
}

/// What a volume mounted at `mount_point` is shown as: the folder a desktop
/// named after it (`KINGSTON`), else its mount point.
#[must_use]
pub fn volume_name(mount_point: &Path) -> Cow<'_, str> {
    okapi_platform::media_folder(mount_point)
        .map_or_else(|| mount_point.to_string_lossy(), Cow::Borrowed)
}

/// A family of rules, one per rule file: what a user picks to scan or clean,
/// and what the scan's progress is counted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// The targets and single files of `system.json`, and the trashes of the
    /// mounted volumes.
    System,
    /// The caches of `browsers.json`.
    Browsers,
    /// `apps.json`.
    Apps,
    /// `gaming.json`.
    Gaming,
    /// `gpu-cache.json`.
    Gpu,
    /// The folders the user chose, after the rules.
    Custom,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Browsers,
        Self::Apps,
        Self::Gaming,
        Self::Gpu,
        Self::Custom,
    ];

    /// The category of the rules of `file`.
    pub(crate) const fn of_file(file: AppFile) -> Self {
        match file {
            AppFile::Apps => Self::Apps,
            AppFile::Gaming => Self::Gaming,
            AppFile::GpuCache => Self::Gpu,
        }
    }

    /// The categories of a group: those of its rules `origins`.
    #[must_use]
    pub fn of_group(origins: &[Origin]) -> BTreeSet<Self> {
        origins.iter().map(Origin::category).collect()
    }

    /// Whether a group of `categories` is among those `chosen` (all when none
    /// is): one of its rules is.
    #[must_use]
    pub fn is_chosen(categories: &BTreeSet<Self>, chosen: &BTreeSet<Self>) -> bool {
        chosen.is_empty() || !chosen.is_disjoint(categories)
    }

    /// Its stable key (`apps`), for flags and qualified rule names.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Browsers => "browsers",
            Self::Apps => "apps",
            Self::Gaming => "gaming",
            Self::Gpu => "gpu",
            Self::Custom => "custom",
        }
    }
}

/// Whether a group is checked before the user chooses: selected by default
/// (never a cache reset nor a maintenance, invariant 5) and removable without
/// the administrator. The one rule of every interface.
#[must_use]
pub const fn checked_by_default(selected_by_default: bool, needs_admin: bool) -> bool {
    selected_by_default && !needs_admin
}

/// Whether the choices the user kept, `unchecked`, uncheck a group of the
/// rules `keys`: one of its rules among them is enough, a root shared with
/// a rule unchecked goes with it. A choice kept only ever unchecks
/// (invariant 5).
#[must_use]
pub fn unchecked_by_choice<Key>(
    keys: impl IntoIterator<Item = Key>,
    unchecked: &BTreeSet<OriginKey>,
) -> bool
where
    Key: std::borrow::Borrow<OriginKey>,
{
    keys.into_iter().any(|key| unchecked.contains(key.borrow()))
}

/// Why a root that exists was not walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafeReason {
    /// It was replaced between its check and its walk.
    Replaced,
    /// It is a symbolic link.
    Link,
    /// A directory was expected.
    NotADirectory,
    /// A regular file was expected.
    NotAFile,
    /// It is where a browser keeps its data: only that browser's rules,
    /// which wait for its lock, empty it.
    BrowserData,
}

/// Something a scan could not do, or chose not to do.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanIssue {
    /// Nothing was offered: nothing was scanned, or the scan was cancelled
    /// (its statistics and other issues then say how far it went).
    Stopped(Stop),
    /// The rule asks for an age reaching before the clock's origin: nothing
    /// can be old enough.
    AgeBeyondClock { origin: Origin },
    /// The rule uses a matcher the scan does not handle yet.
    Unsupported { origin: Origin },
    /// A path of the rule cannot be resolved.
    Unresolvable {
        origin: Origin,
        error: TemplateError,
    },
    /// A root, or a directory it expands to, exists but cannot be read.
    UnreadableRoot {
        origins: Vec<Origin>,
        path: PathBuf,
        error: io::ErrorKind,
    },
    /// A root exists but is not what the rule expects.
    UnsafeRoot {
        origins: Vec<Origin>,
        path: PathBuf,
        reason: UnsafeReason,
    },
    /// The root would hold a variable's directory (invariant 6).
    ProtectedRoot {
        origins: Vec<Origin>,
        path: PathBuf,
        variable: Variable,
    },
    /// The root is excluded by the user.
    Excluded { origins: Vec<Origin>, path: PathBuf },
    /// A limit held entries back below this root.
    LimitReached {
        origins: Vec<Origin>,
        root: PathBuf,
        limit: Limit,
    },
    /// A folder the user chose is not scanned: why, even when it is only
    /// absent (unlike a rule's root): the user named it.
    CustomFolderRefused {
        origin: Origin,
        refusal: CustomFolderRefusal,
    },
}

impl ScanIssue {
    /// Whether this issue stopped the whole scan: the report then offers
    /// nothing, which does not mean there is nothing to clean.
    #[must_use]
    pub const fn stops_the_scan(&self) -> bool {
        matches!(self, Self::Stopped(_))
    }

    /// Its stable name, for the privileged helper's answer.
    #[must_use]
    pub const fn key(&self) -> &'static str {
        match self {
            Self::Stopped(_) => "stopped",
            Self::AgeBeyondClock { .. } => "ageBeyondClock",
            Self::Unsupported { .. } => "unsupported",
            Self::Unresolvable { .. } => "unresolvable",
            Self::UnreadableRoot { .. } => "unreadableRoot",
            Self::UnsafeRoot { .. } => "unsafeRoot",
            Self::ProtectedRoot { .. } => "protectedRoot",
            Self::Excluded { .. } => "excluded",
            Self::LimitReached { .. } => "limitReached",
            Self::CustomFolderRefused { .. } => "customFolderRefused",
        }
    }

    /// The rules it concerns; none for a stop, which concerns them all.
    #[must_use]
    pub fn origins(&self) -> &[Origin] {
        match self {
            Self::Stopped(_) => &[],
            Self::AgeBeyondClock { origin }
            | Self::Unsupported { origin }
            | Self::Unresolvable { origin, .. }
            | Self::CustomFolderRefused { origin, .. } => std::slice::from_ref(origin),
            Self::UnreadableRoot { origins, .. }
            | Self::UnsafeRoot { origins, .. }
            | Self::ProtectedRoot { origins, .. }
            | Self::Excluded { origins, .. }
            | Self::LimitReached { origins, .. } => origins,
        }
    }
}

/// How many entries were held back, by reason: below the roots, among the
/// directories a rule's paths expand to, and among the single file targets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub(crate) links: u64,
    pub(crate) special_files: u64,
    pub(crate) other_filesystems: u64,
    pub(crate) reserved_directories: u64,
    pub(crate) unreadable: u64,
    pub(crate) replaced: u64,
    pub(crate) recent: u64,
    pub(crate) excluded: u64,
    pub(crate) protected_names: u64,
    pub(crate) not_owned: u64,
    pub(crate) hard_linked: u64,
    pub(crate) trash_kept: u64,
}

impl ScanStats {
    /// Symbolic links held back; those of a trash go with their entry.
    #[must_use]
    pub const fn links(&self) -> u64 {
        self.links
    }

    /// Sockets, pipes and devices.
    #[must_use]
    pub const fn special_files(&self) -> u64 {
        self.special_files
    }

    /// Files and directories on another device, or the root of a mount (a
    /// bind mount of the same device included).
    #[must_use]
    pub const fn other_filesystems(&self) -> u64 {
        self.other_filesystems
    }

    /// Entries that are a variable's directory or one of its ancestors (reached
    /// through a bind mount), another scan root (nested, or a file target),
    /// or a directory a browser keeps its data in.
    #[must_use]
    pub const fn reserved_directories(&self) -> u64 {
        self.reserved_directories
    }

    /// Entries that could not be read.
    #[must_use]
    pub const fn unreadable(&self) -> u64 {
        self.unreadable
    }

    /// Directories that were not, once opened, the directory judged a moment
    /// before (swapped for a link, or replaced).
    #[must_use]
    pub const fn replaced(&self) -> u64 {
        self.replaced
    }

    /// Entries that changed after the cutoff.
    #[must_use]
    pub const fn recent(&self) -> u64 {
        self.recent
    }

    /// Entries the user excluded.
    #[must_use]
    pub const fn excluded(&self) -> u64 {
        self.excluded
    }

    /// Entries whose name the rules protect, or one a running session relies
    /// on (locks, X11 socket directories, private temporary directories).
    #[must_use]
    pub const fn protected_names(&self) -> u64 {
        self.protected_names
    }

    /// Entries of another user in a sticky directory (`/tmp`): only their
    /// owner, the directory's or root may remove them.
    #[must_use]
    pub const fn not_owned(&self) -> u64 {
        self.not_owned
    }

    /// Files with other names below a root that keeps them: removing one of
    /// their names frees nothing.
    #[must_use]
    pub const fn hard_linked(&self) -> u64 {
        self.hard_linked
    }

    /// Entries of a trash held back whole: their `.trashinfo` does not say
    /// they went there long enough ago, or part of them may not go (that
    /// part counted besides, by why it stays).
    #[must_use]
    pub const fn trash_kept(&self) -> u64 {
        self.trash_kept
    }

    /// Counts one entry held back for `reason`.
    pub(crate) const fn count(&mut self, reason: HoldBack) {
        let counter = match reason {
            HoldBack::Excluded => &mut self.excluded,
            HoldBack::ProtectedName => &mut self.protected_names,
            HoldBack::Link => &mut self.links,
            HoldBack::Special => &mut self.special_files,
            HoldBack::Unreadable => &mut self.unreadable,
            HoldBack::OtherFilesystem => &mut self.other_filesystems,
            HoldBack::Reserved => &mut self.reserved_directories,
            HoldBack::Recent => &mut self.recent,
            HoldBack::NotOwned => &mut self.not_owned,
            HoldBack::HardLinked => &mut self.hard_linked,
        };
        *counter += 1;
    }

    pub(crate) const fn add(&mut self, other: &Self) {
        // Destructured: a new counter cannot be forgotten here.
        let Self {
            links,
            special_files,
            other_filesystems,
            reserved_directories,
            unreadable,
            replaced,
            recent,
            excluded,
            protected_names,
            not_owned,
            hard_linked,
            trash_kept,
        } = *other;
        self.links += links;
        self.special_files += special_files;
        self.other_filesystems += other_filesystems;
        self.reserved_directories += reserved_directories;
        self.unreadable += unreadable;
        self.replaced += replaced;
        self.recent += recent;
        self.excluded += excluded;
        self.protected_names += protected_names;
        self.not_owned += not_owned;
        self.hard_linked += hard_linked;
        self.trash_kept += trash_kept;
    }
}

/// The identifier of an offered entry, valid only in the report that gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId {
    report: u64,
    index: usize,
}

/// An entry a scan offers for cleaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanItem {
    id: ItemId,
    item: FoundItem,
}

impl ScanItem {
    #[must_use]
    pub const fn id(&self) -> ItemId {
        self.id
    }

    /// Its canonical path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.item.found.path
    }

    /// Its size in bytes, a whole directory's included.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.item.found.size
    }

    /// When it last changed, content or inode: what its age is measured on. For
    /// a directory, the most recent change of the directory and everything in it.
    #[must_use]
    pub const fn last_change(&self) -> SystemTime {
        self.item.found.last_change
    }

    #[must_use]
    pub const fn kind(&self) -> EntryKind {
        self.item.found.kind
    }

    /// What the entry was when scanned: cleaning checks it has not been replaced.
    #[must_use]
    pub const fn identity(&self) -> FileIdentity {
        self.item.found.identity
    }

    /// The canonical scan root it lies below (the file itself for a file target).
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.item.root
    }

    /// Anything modified after this instant makes the entry too recent: cleaning
    /// checks it again, descendants included (invariant 2).
    #[must_use]
    pub const fn cutoff(&self) -> SystemTime {
        self.item.cutoff
    }
}

/// The entries one rule (or several sharing a root) offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanGroup {
    attributes: GroupAttributes,
    items: Vec<ScanItem>,
}

impl ScanGroup {
    /// Every rule whose root this is.
    #[must_use]
    pub fn origins(&self) -> &[Origin] {
        &self.attributes.origins
    }

    /// The rule name or subcategory shown for the group.
    #[must_use]
    pub const fn label(&self) -> &Label {
        &self.attributes.label
    }

    /// What its rules say they remove, as the rules
    /// write it: one text per rule that has one, in their order, never twice.
    #[must_use]
    pub fn descriptions(&self) -> &[Label] {
        &self.attributes.descriptions
    }

    /// The section that gathers related rules.
    #[must_use]
    pub const fn rule_group(&self) -> Option<&Label> {
        self.attributes.rule_group.as_ref()
    }

    /// The browser whose cache the group is, when its label is a browser
    /// cache's: that of its first rule, which gives the label.
    #[must_use]
    pub fn browser(&self) -> Option<BrowserKind> {
        match self.attributes.origins.first() {
            Some(Origin::Browser { browser, .. }) => Some(*browser),
            _ => None,
        }
    }

    /// The folder the user chose whose contents the group is, when its label
    /// is that folder's: that of its first rule, which gives the label. Its
    /// label is then a path, never translated.
    #[must_use]
    pub fn custom_folder(&self) -> Option<&CustomFolder> {
        match self.attributes.origins.first() {
            Some(Origin::Custom { folder }) => Some(folder),
            _ => None,
        }
    }

    /// Where the volume whose trash the group empties is mounted, when its
    /// label is to name that volume ([`volume_name`]): that of its first
    /// rule, which gives the label. None for the trash of the home folder,
    /// even when a link puts it on a volume.
    #[must_use]
    pub fn volume(&self) -> Option<&Path> {
        match self.attributes.origins.first() {
            Some(Origin::VolumeTrash { mount_point, .. }) => Some(mount_point),
            _ => None,
        }
    }

    /// Whether it empties a trash: what it removes is gone for good.
    #[must_use]
    pub const fn is_trash(&self) -> bool {
        self.attributes.trash
    }

    /// The locks of the browsers whose caches the group holds.
    #[must_use]
    pub const fn locks(&self) -> &BTreeSet<BrowserLock> {
        &self.attributes.locks
    }

    /// A performance cache: clearing it slows the next launch.
    #[must_use]
    pub const fn is_cache_reset(&self) -> bool {
        self.attributes.cache_reset
    }

    /// Never for a performance cache (invariant 5).
    #[must_use]
    pub const fn is_selected_by_default(&self) -> bool {
        self.attributes.selected_by_default
    }

    /// Whether the group is checked before the user chooses.
    #[must_use]
    pub const fn is_checked_by_default(&self) -> bool {
        checked_by_default(
            self.attributes.selected_by_default,
            self.attributes.needs_admin,
        )
    }

    /// Removing these entries goes through the privileged helper.
    #[must_use]
    pub const fn needs_admin(&self) -> bool {
        self.attributes.needs_admin
    }

    #[must_use]
    pub fn items(&self) -> &[ScanItem] {
        &self.items
    }

    /// The bytes all its entries hold.
    #[must_use]
    pub fn total_size(&self) -> u64 {
        self.items
            .iter()
            .fold(0, |total, item| total.saturating_add(item.size()))
    }
}

/// What a scan found. It cannot be serialized nor built outside the engine,
/// so it stays in the process that scanned: cleaning takes the report and the
/// identifiers of the entries to remove (invariant 1).
#[derive(Debug)]
pub struct ScanReport {
    id: u64,
    groups: Vec<ScanGroup>,
    /// Where each entry is, by the index of its identifier.
    locations: Vec<(usize, usize)>,
    issues: Vec<ScanIssue>,
    stats: ScanStats,
    /// The identity of every root, walked or withheld, and of every directory
    /// a browser keeps its data in: cleaning judges an entry against them as
    /// the scan did.
    roots: BTreeSet<FileIdentity>,
    maintenances: Vec<MaintenanceFound>,
}

impl ScanReport {
    /// Groups in the order of the rule files, then of the rules.
    #[must_use]
    pub fn groups(&self) -> &[ScanGroup] {
        &self.groups
    }

    /// The maintenance operations chosen whose place is there, in the order
    /// of the rule files: no entry of theirs is offered, nor counted in the
    /// groups; none when the scan stopped.
    #[must_use]
    pub fn maintenances(&self) -> &[MaintenanceFound] {
        &self.maintenances
    }

    /// The size of everything offered: the sum over groups, each entry once.
    #[must_use]
    pub fn total_size(&self) -> u64 {
        self.groups
            .iter()
            .map(ScanGroup::total_size)
            .fold(0, u64::saturating_add)
    }

    /// The groups but the trashes of volumes ([`ScanGroup::volume`]), those
    /// of internal disks included: a total kept for later must not count a
    /// key since unplugged.
    pub fn groups_off_volumes(&self) -> impl Iterator<Item = &ScanGroup> {
        self.groups.iter().filter(|group| group.volume().is_none())
    }

    #[must_use]
    pub fn issues(&self) -> &[ScanIssue] {
        &self.issues
    }

    #[must_use]
    pub const fn stats(&self) -> &ScanStats {
        &self.stats
    }

    /// The entry with this identifier and its group, if the identifier comes
    /// from this report.
    #[must_use]
    pub fn find(&self, id: ItemId) -> Option<(&ScanGroup, &ScanItem)> {
        if id.report != self.id {
            return None;
        }
        let &(group, item) = self.locations.get(id.index)?;
        let group = self.groups.get(group)?;
        Some((group, group.items.get(item)?))
    }

    /// The size the scan saw of the entry with this identifier, if the
    /// identifier comes from this report.
    #[must_use]
    pub fn size_of(&self, id: ItemId) -> Option<u64> {
        self.find(id).map(|(_, item)| item.size())
    }

    /// The locks held of the browsers whose caches these identifiers are in,
    /// one per place a lock is read at (a profile of Firefox has its own):
    /// what to ask the user about before cleaning them.
    #[must_use]
    pub fn open_browsers(&self, ids: &[ItemId]) -> Vec<BrowserLock> {
        let locks: BTreeSet<&BrowserLock> = ids
            .iter()
            .filter_map(|id| self.find(*id))
            .flat_map(|(group, _)| group.locks())
            .collect();
        locks
            .into_iter()
            .filter(|lock| lock.is_held())
            .inspect(|lock| {
                tracing::info!(browser = lock.browser.key(), lock = ?lock.lock, "browser open");
            })
            .cloned()
            .collect()
    }

    pub(crate) const fn roots(&self) -> &BTreeSet<FileIdentity> {
        &self.roots
    }
}

impl ScanItem {
    pub(crate) const fn found_item(&self) -> &FoundItem {
        &self.item
    }
}

/// The lock a running browser holds in its user-data directory (Chromium)
/// or in a profile (Firefox): while it is held, the browser's caches are not
/// to be emptied.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BrowserLock {
    browser: BrowserKind,
    /// The lock itself: a link that may point nowhere (Chromium), or a file
    /// that stays, locked while the browser runs (Firefox).
    lock: PathBuf,
    /// The directory the lock is in, as it was read: what the browser keeps
    /// open, compared through its links when it is asked about.
    user_data: PathBuf,
    /// How the lock tells that the browser runs: by its family, and for a
    /// link by the namespace its installation runs in.
    kind: LockKind,
}

impl BrowserLock {
    pub(crate) const fn new(
        browser: BrowserKind,
        lock: PathBuf,
        user_data: PathBuf,
        kind: LockKind,
    ) -> Self {
        Self {
            browser,
            lock,
            user_data,
            kind,
        }
    }

    #[must_use]
    pub const fn browser(&self) -> BrowserKind {
        self.browser
    }

    /// How the browser tells that it runs.
    #[must_use]
    pub const fn lock_kind(&self) -> LockKind {
        self.kind
    }

    #[must_use]
    pub fn lock(&self) -> &Path {
        &self.lock
    }

    #[must_use]
    pub fn user_data(&self) -> &Path {
        &self.user_data
    }

    /// Whether the browser runs: its lock is there and not left by a browser
    /// gone (`okapi_platform::lock_is_live`); a lock that cannot be judged
    /// is held (a browser not known closed is not emptied).
    #[must_use]
    pub fn is_held(&self) -> bool {
        okapi_platform::lock_is_live(&self.lock, self.lock_kind())
    }
}

/// The attributes of a group, before its entries are known.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per attribute of the rules, each merged its own way (`merge`)"
)]
pub(crate) struct GroupAttributes {
    pub(crate) origins: Vec<Origin>,
    pub(crate) label: Label,
    /// What each of its rules says it removes, in their order, each text once.
    pub(crate) descriptions: Vec<Label>,
    pub(crate) rule_group: Option<Label>,
    pub(crate) cache_reset: bool,
    pub(crate) selected_by_default: bool,
    pub(crate) needs_admin: bool,
    /// Its files with other names are kept ([`crate::walk::WalkContext`]).
    pub(crate) keep_hard_linked: bool,
    /// Its roots are the `files` folders of trashes ([`crate::trash`]).
    pub(crate) trash: bool,
    /// The locks of the browsers it empties, those of every rule it gathers.
    pub(crate) locks: BTreeSet<BrowserLock>,
}

impl GroupAttributes {
    /// The attributes of the rule `origin` alone, which resets no cache,
    /// needs no administrator, keeps no file of other names, empties no
    /// trash and waits for no browser.
    pub(crate) fn plain(
        origin: Origin,
        label: Label,
        descriptions: Vec<Label>,
        selected_by_default: bool,
    ) -> Self {
        Self {
            origins: vec![origin],
            label,
            descriptions,
            rule_group: None,
            cache_reset: false,
            selected_by_default,
            needs_admin: false,
            keep_hard_linked: false,
            trash: false,
            locks: BTreeSet::new(),
        }
    }

    /// Whether one of its rules is a folder the user chose.
    pub(crate) fn holds_a_custom_folder(&self) -> bool {
        self.origins
            .iter()
            .any(|origin| matches!(origin, Origin::Custom { .. }))
    }

    /// Merges the rules of another group sharing a root: the group is
    /// unselected and a cache reset if either rule is, and keeps the files
    /// with other names, or empties a trash, if either rule does.
    pub(crate) fn merge(&mut self, other: Self) {
        self.origins.extend(other.origins);
        for description in other.descriptions {
            if !self.descriptions.contains(&description) {
                self.descriptions.push(description);
            }
        }
        self.cache_reset |= other.cache_reset;
        self.selected_by_default &= other.selected_by_default;
        self.needs_admin |= other.needs_admin;
        self.keep_hard_linked |= other.keep_hard_linked;
        self.trash |= other.trash;
        self.locks.extend(other.locks);
    }
}

/// An entry found, with the root it was found under, the cutoff it was
/// judged against, whether its files with other names were kept and whether
/// it is an entry of a trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FoundItem {
    pub(crate) found: Found,
    pub(crate) root: PathBuf,
    pub(crate) root_identity: FileIdentity,
    pub(crate) cutoff: SystemTime,
    pub(crate) keep_hard_linked: bool,
    /// Its root is the `files` folder of a trash: the `.trashinfo` of the
    /// entry right below it that holds this one is read before it goes.
    pub(crate) trash: bool,
}

/// Builds a report, numbering its entries.
pub(crate) struct ReportBuilder {
    report: ScanReport,
}

impl ReportBuilder {
    pub(crate) fn new() -> Self {
        Self {
            report: ScanReport {
                id: report_nonce(),
                groups: Vec::new(),
                locations: Vec::new(),
                issues: Vec::new(),
                stats: ScanStats::default(),
                roots: BTreeSet::new(),
                maintenances: Vec::new(),
            },
        }
    }

    /// The scan was cancelled after `roots_done` roots of `roots_total`, and
    /// `entries_seen` entries: no group is offered, the statistics and issues gathered so
    /// far stay.
    pub(crate) fn cancel(&mut self, roots_done: usize, roots_total: usize, entries_seen: u64) {
        tracing::info!(
            roots_done,
            roots_total,
            entries_seen,
            stats = ?self.report.stats,
            issues = self.report.issues.len(),
            "scan cancelled"
        );
        self.report.issues.push(ScanIssue::Stopped(Stop::Cancelled));
    }

    /// How many issues so far.
    pub(crate) const fn issue_count(&self) -> usize {
        self.report.issues.len()
    }

    /// Records `issue`; a cancellation goes through [`Self::cancel`], which
    /// traces it as such rather than as a failure.
    pub(crate) fn issue(&mut self, issue: ScanIssue) {
        if issue.stops_the_scan() {
            tracing::error!(?issue, "scan stopped");
        } else {
            tracing::warn!(?issue, "scan issue");
        }
        self.report.issues.push(issue);
    }

    pub(crate) const fn add_stats(&mut self, stats: &ScanStats) {
        self.report.stats.add(stats);
    }

    /// Adds a group, unless it offers nothing.
    pub(crate) fn group(&mut self, attributes: GroupAttributes, found: Vec<FoundItem>) {
        if found.is_empty() {
            return;
        }
        let group = self.report.groups.len();
        let items = found
            .into_iter()
            .enumerate()
            .map(|(position, item)| {
                let id = ItemId {
                    report: self.report.id,
                    index: self.report.locations.len(),
                };
                self.report.locations.push((group, position));
                ScanItem { id, item }
            })
            .collect();
        self.report.groups.push(ScanGroup { attributes, items });
    }

    pub(crate) fn roots(&mut self, roots: BTreeSet<FileIdentity>) {
        self.report.roots = roots;
    }

    pub(crate) fn maintenances(&mut self, maintenances: Vec<MaintenanceFound>) {
        self.report.maintenances = maintenances;
    }

    pub(crate) fn finish(self) -> ScanReport {
        self.report
    }
}

/// A number that differs from one report to the next with overwhelming
/// probability, so an identifier from another report (or another run) is not
/// taken for one of this report, whether it comes from the scan or from a
/// tool of `okapi-tools`.
#[must_use]
pub fn report_nonce() -> u64 {
    use std::hash::{BuildHasher, RandomState};

    RandomState::new().hash_one(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use okapi_rules::{Label, RuleId, TemplatePath};

    use super::*;

    #[test]
    fn a_rule_s_key_is_its_name_in_the_rules() {
        let label = |text: &str| Label::try_from(text.to_owned()).unwrap();
        let path = |text: &str| TemplatePath::try_from(text.to_owned()).unwrap();
        let target = Origin::SystemTarget {
            subcategory: label("Crash reports"),
            path: path("/var/crash"),
        };
        assert_eq!(
            target.key(),
            ["systemTarget", "Crash reports", "/var/crash"]
        );
        let file = Origin::SystemFile {
            subcategory: label("Crash reports"),
            path: path("/var/crash"),
        };
        assert_eq!(file.key(), ["systemFile", "Crash reports", "/var/crash"]);
        for app_file in [AppFile::Apps, AppFile::Gaming] {
            let app = Origin::App {
                file: app_file,
                id: RuleId::try_from("pip".to_owned()).unwrap(),
            };
            assert_eq!(app.key(), ["app", "pip"], "the same in any file");
        }
        let browser = Origin::Browser {
            browser: BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::OperaGx),
            directory: RelativePath::try_from("Cache/Cache_Data".to_owned()).unwrap(),
        };
        assert_eq!(browser.key(), ["browser", "operaGX", "Cache/Cache_Data"]);
        let other_subcategory = Origin::SystemTarget {
            subcategory: label("Logs"),
            path: path("/var/crash"),
        };
        assert_ne!(other_subcategory.key(), target.key());
    }

    #[test]
    fn each_rule_file_has_its_category() {
        let app = |file, id: &str| Origin::App {
            file,
            id: RuleId::try_from(id.to_owned()).unwrap(),
        };
        assert_eq!(app(AppFile::Apps, "pip").category(), Category::Apps);
        assert_eq!(app(AppFile::Gaming, "steam").category(), Category::Gaming);
        assert_eq!(app(AppFile::GpuCache, "mesa").category(), Category::Gpu);
        let label = Label::try_from("Temp".to_owned()).unwrap();
        let path = TemplatePath::try_from("/tmp".to_owned()).unwrap();
        let target = Origin::SystemTarget {
            subcategory: label.clone(),
            path: path.clone(),
        };
        assert_eq!(target.category(), Category::System);
        let on_a_volume = Origin::VolumeTrash {
            subcategory: label.clone(),
            mount_point: PathBuf::from("/media/key"),
        };
        assert_eq!(on_a_volume.category(), Category::System);
        assert_eq!(
            Origin::SystemFile {
                subcategory: label,
                path
            }
            .category(),
            Category::System
        );
        let names: Vec<_> = Category::ALL
            .iter()
            .map(|category| category.name())
            .collect();
        assert_eq!(
            names,
            ["system", "browsers", "apps", "gaming", "gpu", "custom"]
        );
    }

    #[test]
    fn a_group_is_chosen_when_one_of_its_rules_is() {
        let app = |file, id: &str| Origin::App {
            file,
            id: RuleId::try_from(id.to_owned()).unwrap(),
        };
        let shared =
            Category::of_group(&[app(AppFile::Apps, "pip"), app(AppFile::GpuCache, "mesa")]);
        assert_eq!(shared, BTreeSet::from([Category::Apps, Category::Gpu]));
        let gpu = Category::of_group(&[app(AppFile::GpuCache, "mesa")]);
        let apps = BTreeSet::from([Category::Apps]);
        assert!(Category::is_chosen(&shared, &apps));
        assert!(!Category::is_chosen(&gpu, &apps));
        assert!(
            Category::is_chosen(&gpu, &BTreeSet::new()),
            "none chosen: all"
        );
    }

    #[test]
    fn the_default_check_needs_a_preselection_and_no_administrator() {
        assert!(checked_by_default(true, false));
        assert!(!checked_by_default(false, false), "invariant 5");
        assert!(!checked_by_default(true, true));
        assert!(!checked_by_default(false, true));
    }

    #[test]
    fn one_rule_unchecked_unchecks_the_group_it_shares_a_root_with() {
        let key = |name: &str| vec!["app".to_owned(), name.to_owned()];
        let unchecked = BTreeSet::from([key("pip")]);
        assert!(unchecked_by_choice([key("npm"), key("pip")], &unchecked));
        assert!(!unchecked_by_choice([key("npm")], &unchecked));
        assert!(!unchecked_by_choice([key("pip")], &BTreeSet::new()));
        assert!(!unchecked_by_choice(Vec::<OriginKey>::new(), &unchecked));
    }

    /// The names scripts and the history read: public, never renamed.
    #[test]
    fn every_stop_reason_and_result_keeps_its_name() {
        use std::io::ErrorKind;

        use okapi_rules::Variable;

        use crate::{KeepReason, Stop};

        let stops = [
            (Stop::UnsupportedSystem, "unsupportedSystem"),
            (
                Stop::MissingVariable {
                    variable: Variable::Config,
                },
                "missingVariable",
            ),
            (
                Stop::UnreadableVariable {
                    variable: Variable::Config,
                    path: "/home/ana/.config".into(),
                    error: ErrorKind::PermissionDenied,
                },
                "unreadableVariable",
            ),
            (Stop::MinAgeBeyondClock, "minAgeBeyondClock"),
            (Stop::Cancelled, "cancelled"),
        ];
        for (stop, name) in stops {
            assert_eq!(stop.key(), name);
        }
        let failed = KeepReason::Failed {
            kind: ErrorKind::PermissionDenied,
            code: Some(13),
        };
        let reasons = [
            (KeepReason::UnknownItem, "unknown_item"),
            (KeepReason::Replaced, "replaced"),
            (KeepReason::Recent, "recent"),
            (KeepReason::Changed, "changed"),
            (KeepReason::Excluded, "excluded"),
            (KeepReason::Protected, "protected"),
            (failed, "failed"),
            (KeepReason::Cancelled, "cancelled"),
            (KeepReason::BrowserOpen, "browser_open"),
            (KeepReason::NoLongerChosen, "no_longer_chosen"),
        ];
        // Every reason is listed: one added does not compile here, then
        // fails until it is listed, and read back by `from_key`.
        let place = |reason: KeepReason| match reason {
            KeepReason::UnknownItem => 0,
            KeepReason::Replaced => 1,
            KeepReason::Recent => 2,
            KeepReason::Changed => 3,
            KeepReason::Excluded => 4,
            KeepReason::Protected => 5,
            KeepReason::Failed { .. } => 6,
            KeepReason::Cancelled => 7,
            KeepReason::BrowserOpen => 8,
            KeepReason::NoLongerChosen => 9,
        };
        assert_eq!(
            reasons.map(|(reason, _)| place(reason)),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
        );
        for (reason, name) in reasons {
            assert_eq!(reason.key(), name);
            // Read back as another process writes it: the name, the code.
            let code = match reason {
                KeepReason::Failed { code, .. } => code,
                _ => None,
            };
            assert_eq!(KeepReason::from_key(name, code), Some(reason), "{name}");
        }
        assert_eq!(KeepReason::from_key("unknown", None), None);
        assert_eq!(
            KeepReason::from_key("failed", None),
            Some(KeepReason::Failed {
                kind: ErrorKind::Other,
                code: None
            }),
            "a refusal without its number: of unknown kind"
        );
    }

    /// The names of the results, read back as another process writes them.
    #[test]
    fn every_result_keeps_its_name() {
        use std::io::ErrorKind;

        use crate::{CleanResult, KeepReason};

        let failed = KeepReason::Failed {
            kind: ErrorKind::PermissionDenied,
            code: Some(13),
        };
        let results = [
            (CleanResult::Removed { bytes: 1 }, "removed"),
            (
                CleanResult::Partial {
                    bytes: 1,
                    reason: failed,
                },
                "partial",
            ),
            (CleanResult::Gone, "gone"),
            (CleanResult::Kept(failed), "kept"),
        ];
        let place = |result: CleanResult| match result {
            CleanResult::Removed { .. } => 0,
            CleanResult::Partial { .. } => 1,
            CleanResult::Gone => 2,
            CleanResult::Kept(_) => 3,
        };
        assert_eq!(results.map(|(result, _)| place(result)), [0, 1, 2, 3]);
        for (result, name) in results {
            assert_eq!(result.key(), name);
            let (bytes, reason) = match result {
                CleanResult::Removed { bytes } => (Some(bytes), None),
                CleanResult::Partial { bytes, reason } => (Some(bytes), Some(reason)),
                CleanResult::Gone => (None, None),
                CleanResult::Kept(reason) => (None, Some(reason)),
            };
            assert_eq!(
                CleanResult::from_key(name, bytes, reason),
                Some(result),
                "{name}"
            );
        }
        for (name, bytes, reason) in [
            ("unknown", Some(1), Some(failed)),
            ("removed", None, None),
            ("partial", Some(1), None),
            ("kept", Some(1), None),
        ] {
            assert_eq!(
                CleanResult::from_key(name, bytes, reason),
                None,
                "{name} {bytes:?} {reason:?}"
            );
        }
    }

    /// The names of the issues, and the rules each concerns: what the
    /// privileged helper answers with, and filters its answer on.
    #[test]
    fn every_issue_keeps_its_name_and_its_rules() {
        let label = Label::try_from("Crash".to_owned()).unwrap();
        let origin = Origin::SystemTarget {
            subcategory: label,
            path: TemplatePath::try_from("/var/crash".to_owned()).unwrap(),
        };
        let other = Origin::App {
            file: AppFile::Apps,
            id: RuleId::try_from("pip".to_owned()).unwrap(),
        };
        let origins = vec![origin.clone(), other];
        let path = PathBuf::from("/var/crash");
        let issues = [
            (ScanIssue::Stopped(Stop::Cancelled), "stopped", 0),
            (
                ScanIssue::AgeBeyondClock {
                    origin: origin.clone(),
                },
                "ageBeyondClock",
                1,
            ),
            (
                ScanIssue::Unsupported {
                    origin: origin.clone(),
                },
                "unsupported",
                1,
            ),
            (
                ScanIssue::Unresolvable {
                    origin,
                    error: TemplateError::MissingVariable {
                        variable: Variable::Home,
                    },
                },
                "unresolvable",
                1,
            ),
            (
                ScanIssue::UnreadableRoot {
                    origins: origins.clone(),
                    path: path.clone(),
                    error: io::ErrorKind::PermissionDenied,
                },
                "unreadableRoot",
                2,
            ),
            (
                ScanIssue::UnsafeRoot {
                    origins: origins.clone(),
                    path: path.clone(),
                    reason: UnsafeReason::Link,
                },
                "unsafeRoot",
                2,
            ),
            (
                ScanIssue::ProtectedRoot {
                    origins: origins.clone(),
                    path: path.clone(),
                    variable: Variable::Home,
                },
                "protectedRoot",
                2,
            ),
            (
                ScanIssue::Excluded {
                    origins: origins.clone(),
                    path: path.clone(),
                },
                "excluded",
                2,
            ),
            (
                ScanIssue::LimitReached {
                    origins: origins.clone(),
                    root: path,
                    limit: Limit::Depth,
                },
                "limitReached",
                2,
            ),
        ];
        for (issue, name, rules) in issues {
            assert_eq!(issue.key(), name);
            assert_eq!(issue.origins(), &origins[..rules], "{name}");
        }
    }
}
