//! The tree of the directories an analysis met, and what they hold: each
//! node keeps the total of its whole subtree, kept up to date as directories
//! are read, so that a view of a directory costs only its children. A file
//! of several names is counted once, under the first of them by path: the
//! same whatever the order the directories are read in, or read again. Once
//! read, each directory is told what it holds that removing it would not free:
//! the files counted there with a name elsewhere.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::time::Instant;

use okapi_platform::FileIdentity;

/// A directory of the tree, by its place in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u32);

impl NodeId {
    /// The directory the analysis started from.
    pub const ROOT: Self = Self(0);

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// What something takes, files counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    /// On disk: less than `apparent` for a sparse file, more for a small one
    /// (a whole block).
    pub allocated: u64,
    /// As its length says.
    pub apparent: u64,
    pub files: u64,
}

impl Size {
    pub(crate) const fn add(&mut self, other: Self) {
        self.allocated = self.allocated.saturating_add(other.allocated);
        self.apparent = self.apparent.saturating_add(other.apparent);
        self.files = self.files.saturating_add(other.files);
    }

    const fn remove(&mut self, other: Self) {
        self.allocated = self.allocated.saturating_sub(other.allocated);
        self.apparent = self.apparent.saturating_sub(other.apparent);
        self.files = self.files.saturating_sub(other.files);
    }
}

/// Where a directory stands in the analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// Not read yet, or never: the analysis was stopped before it.
    Pending,
    Read,
    /// It could not be opened or listed.
    Unreadable(io::ErrorKind),
    /// It was no longer the directory listed when it was opened (replaced,
    /// or mounted over).
    Changed,
    /// Removed between its listing and its opening (`NotFound`; removed
    /// once opened, it reads as an empty folder): it holds
    /// nothing any more, and that is no doubt (a cache always loses some).
    /// One replaced by a file or a link is [`Self::Changed`].
    Gone,
    /// The root of another mount, not entered: it adds nothing.
    OtherMount,
}

impl NodeState {
    /// Whether what it holds is unknown, so that the sizes above it are
    /// partial.
    const fn is_doubt(self) -> bool {
        matches!(self, Self::Pending | Self::Unreadable(_) | Self::Changed)
    }
}

/// One directory of the tree.
#[derive(Debug)]
struct Node {
    name: OsString,
    /// What it was when listed: a directory opened again must still be it.
    /// `None` for a mount never read.
    identity: Option<FileIdentity>,
    parent: Option<NodeId>,
    state: NodeState,
    /// Some entry of it could not be read: its size misses that one.
    incomplete: bool,
    /// What its whole subtree takes, as far as read.
    total: Size,
    /// How much of `total`, on disk, is of files with a name outside its
    /// subtree: right once [`Tree::held_known`].
    held: u64,
    /// How many nodes of its subtree, itself included, are a doubt or
    /// incomplete: its total is partial while any is.
    doubts: u32,
    /// Its subdirectories, made in one batch: `first .. first + count`.
    first_child: u32,
    children: u32,
}

/// A directory as shown: its name, what it holds, and whether that is all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: NodeId,
    pub name: OsString,
    pub state: NodeState,
    pub total: Size,
    /// How much of `total`, on disk, removing it would not free: files with
    /// another name outside it. `None` until the analysis has settled, and
    /// on a filesystem where files may share their data otherwise, or not
    /// known.
    pub held: Option<u64>,
    /// Some of what it holds could not be read, or not yet.
    pub partial: bool,
}

impl Entry {
    /// What removing it would free on the disk, at least when it is partial;
    /// `None` when that is not known.
    #[must_use]
    pub fn freed(&self) -> Option<u64> {
        self.held
            .map(|held| self.total.allocated.saturating_sub(held))
    }
}

/// A directory and its subdirectories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub directory: Entry,
    pub children: Vec<Entry>,
}

/// A subdirectory met while reading a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Child {
    pub(crate) name: OsString,
    pub(crate) identity: Option<FileIdentity>,
    /// The root of another mount, never entered.
    pub(crate) other_mount: bool,
}

/// A name of a file that has several, met while reading a directory: what
/// the file takes, its name itself counted apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkedName {
    pub(crate) identity: FileIdentity,
    pub(crate) name: OsString,
    pub(crate) size: Size,
    /// How many names the file has on the disk.
    pub(crate) links: u64,
}

/// A name of a file, in the directory that lists it.
#[derive(Debug)]
struct Name {
    directory: NodeId,
    name: OsString,
}

/// A file of several names: what it takes, counted in the directory of the
/// first of them by path. The others wait for that one to go.
#[derive(Debug)]
struct Linked {
    size: Size,
    /// How many names it had on the disk when it was first met.
    links: u64,
    first: Name,
    others: Vec<Name>,
}

impl Linked {
    fn names(&self) -> impl Iterator<Item = &Name> {
        std::iter::once(&self.first).chain(&self.others)
    }

    fn into_names(self) -> impl Iterator<Item = Name> {
        std::iter::once(self.first).chain(self.others)
    }

    /// Whether every name it has on the disk was met.
    fn is_whole(&self) -> bool {
        u64::try_from(self.names().count()).is_ok_and(|names| names >= self.links)
    }
}

/// What recording a directory did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Recorded {
    /// Its subdirectories, in the order given.
    pub(crate) children: Vec<NodeId>,
    /// What it added to the root.
    pub(crate) added: Size,
    /// How many of its names are of a file already counted.
    pub(crate) counted_before: u64,
}

/// The directories met, the root first; a child always comes after its
/// parent. Those a second reading replaced stay, out of the reach of the
/// root, for [`Tree::successor`] to know them.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    /// The files of several names met.
    linked: HashMap<FileIdentity, Linked>,
    /// [`Self::hold`] was called: `held` is right in every directory.
    held_known: bool,
}

impl Tree {
    /// A tree of the root alone, not read yet.
    pub(crate) fn new(root_name: OsString, root_identity: FileIdentity) -> Self {
        Self {
            nodes: vec![Node {
                name: root_name,
                identity: Some(root_identity),
                parent: None,
                state: NodeState::Pending,
                incomplete: false,
                total: Size::default(),
                held: 0,
                doubts: 1,
                first_child: 0,
                children: 0,
            }],
            linked: HashMap::new(),
            held_known: false,
        }
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    /// The node `id` and each of its ancestors, up to the root.
    fn lineage(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |id| self.node(*id).and_then(|node| node.parent))
    }

    /// Adds `change` to the doubts of `id` and of each ancestor. A count
    /// that would go below zero is a fault: said, and left at one, so that
    /// the sizes above it stay partial rather than seem whole.
    fn add_doubts(&mut self, id: NodeId, change: i64) {
        let lineage: Vec<NodeId> = self.lineage(id).collect();
        for ancestor in lineage {
            let node = &mut self.nodes[ancestor.index()];
            node.doubts = u32::try_from(i64::from(node.doubts) + change).unwrap_or_else(|_| {
                tracing::error!(?ancestor, change, "doubts counted wrong: kept partial");
                1
            });
        }
    }

    /// Adds `size` to `id` and to each ancestor.
    fn count(&mut self, id: NodeId, size: Size) {
        let lineage: Vec<NodeId> = self.lineage(id).collect();
        for ancestor in lineage {
            self.nodes[ancestor.index()].total.add(size);
        }
    }

    /// Takes `size`, counted there, off `id` and each ancestor.
    fn uncount(&mut self, id: NodeId, size: Size) {
        let lineage: Vec<NodeId> = self.lineage(id).collect();
        for ancestor in lineage {
            self.nodes[ancestor.index()].total.remove(size);
        }
    }

    /// The path of `name` from the root (excluded), to compare it to
    /// another.
    fn path_of<'a>(&'a self, name: &'a Name) -> Vec<&'a OsStr> {
        let mut path = vec![name.name.as_os_str()];
        path.extend(
            self.lineage(name.directory)
                .filter(|id| *id != NodeId::ROOT)
                .filter_map(|id| self.node(id))
                .map(|node| node.name.as_os_str()),
        );
        path.reverse();
        path
    }

    /// Counts the file `linked`, met in `id`, unless one of its other names
    /// was: it then moves here when this name comes first by path. What it
    /// adds to the root, `None` when it was counted already.
    fn meet(&mut self, id: NodeId, linked: LinkedName) -> Option<Size> {
        let met = Name {
            directory: id,
            name: linked.name,
        };
        let Some(known) = self.linked.get(&linked.identity) else {
            self.count(id, linked.size);
            self.linked.insert(
                linked.identity,
                Linked {
                    size: linked.size,
                    links: linked.links,
                    first: met,
                    others: Vec::new(),
                },
            );
            return Some(linked.size);
        };
        let earlier = self.path_of(&met) < self.path_of(&known.first);
        // As counted: a file that grew meanwhile leaves no remainder.
        let (size, counter) = (known.size, known.first.directory);
        if earlier {
            self.uncount(counter, size);
            self.count(id, size);
        }
        if let Some(known) = self.linked.get_mut(&linked.identity) {
            let other = if earlier {
                std::mem::replace(&mut known.first, met)
            } else {
                met
            };
            known.others.push(other);
        }
        None
    }

    /// The deepest directory that holds both `one` and `other`.
    fn common(&self, mut one: NodeId, mut other: NodeId) -> NodeId {
        // A child always comes after its parent: the later of two different
        // directories is not above the other.
        while one != other {
            let later = if one > other { &mut one } else { &mut other };
            *later = self
                .node(*later)
                .and_then(|node| node.parent)
                .unwrap_or(NodeId::ROOT);
        }
        one
    }

    /// Tells each directory what it holds that removing it would not free:
    /// a file goes only with all its names, so each directory from the one
    /// that counts it up to the deepest that holds them all, excluded, only
    /// holds it; up to the root included when a name was not met. To call
    /// once no directory is being read: a name still to come would pass for
    /// one outside.
    pub(crate) fn hold(&mut self) {
        let started = Instant::now();
        for node in &mut self.nodes {
            node.held = 0;
        }
        let mut unseen = 0_u64;
        let linked = std::mem::take(&mut self.linked);
        for file in linked.values() {
            let whole = file.is_whole();
            let freed_with = whole.then(|| {
                file.others
                    .iter()
                    .fold(file.first.directory, |common, name| {
                        self.common(common, name.directory)
                    })
            });
            unseen += u64::from(!whole);
            let mut holder = Some(file.first.directory);
            while let Some(id) = holder.filter(|id| Some(*id) != freed_with) {
                let node = &mut self.nodes[id.index()];
                node.held = node.held.saturating_add(file.size.allocated);
                holder = node.parent;
            }
        }
        self.linked = linked;
        self.held_known = true;
        tracing::debug!(
            files = self.linked.len(),
            unseen,
            held = self.node(NodeId::ROOT).map(|root| root.held),
            elapsed = ?started.elapsed(),
            "files of several names held"
        );
    }

    /// The files of several names met.
    pub(crate) fn linked_files(&self) -> HashSet<FileIdentity> {
        self.linked.keys().copied().collect()
    }

    /// Counts a file of `size`, counted nowhere, under the first of
    /// `names`; one without a name left is forgotten.
    fn settle(&mut self, identity: FileIdentity, size: Size, links: u64, mut names: Vec<Name>) {
        let Some(first) = (0..names.len()).min_by(|one, other| {
            self.path_of(&names[*one])
                .cmp(&self.path_of(&names[*other]))
        }) else {
            return;
        };
        let first = names.swap_remove(first);
        self.count(first.directory, size);
        self.linked.insert(
            identity,
            Linked {
                size,
                links,
                first,
                others: names,
            },
        );
    }

    /// Takes `identity` out of the files of several names, and what it takes
    /// off where it was counted.
    fn unsettle(&mut self, identity: FileIdentity) -> Option<Linked> {
        let linked = self.linked.remove(&identity)?;
        self.uncount(linked.first.directory, linked.size);
        Some(linked)
    }

    /// The directory `id` and every one below it.
    fn subtree(&self, id: NodeId) -> HashSet<NodeId> {
        let mut found = HashSet::new();
        let mut waiting = vec![id];
        while let Some(id) = waiting.pop() {
            found.insert(id);
            waiting.extend(self.children(id));
        }
        found
    }

    /// Whether `read` can take the place of `id`: the same directory, read
    /// both times, `id` itself not replaced since.
    fn is_same_read(&self, id: NodeId, read: &Self) -> bool {
        let read = read.node(NodeId::ROOT);
        self.node(id).zip(read).is_some_and(|(before, now)| {
            self.successor(id) == Some(id)
                && before.identity == now.identity
                && before.state == NodeState::Read
                && now.state == NodeState::Read
        })
    }

    /// Puts `read`, the directory `id` read again whole, in the place of
    /// what `id` held: `id` stays, the directories below it are new ones
    /// ([`Self::successor`]), its ancestors follow. A file with names on
    /// both sides stays counted once, under the first of those known: those
    /// outside are forgotten once `read` has every name on the disk. A file
    /// whose name in `id` went is still held by the folder of another one,
    /// until that one is read again: whether the name was removed or moved
    /// out of the analysis is not known.
    /// `false`, nothing changed, when `read` is not that directory.
    pub(crate) fn replace(&mut self, id: NodeId, read: Self) -> bool {
        let shift = self.nodes.len().saturating_sub(1);
        if !self.is_same_read(id, &read) || u32::try_from(shift + read.nodes.len()).is_err() {
            return false;
        }
        self.forget_names_in(&self.subtree(id));
        // The root of `read` is `id`, those below it follow the nodes there.
        let moved = |NodeId(index): NodeId| match index {
            0 => id,
            // Below the count checked above.
            index => NodeId(index + u32::try_from(shift).unwrap_or(u32::MAX)),
        };
        let mut nodes = read.nodes.into_iter().map(|node| Node {
            parent: node.parent.map(moved),
            first_child: moved(NodeId(node.first_child)).0,
            ..node
        });
        let Some(root) = nodes.next() else {
            return false;
        };
        self.nodes.extend(nodes);
        let parent = self.nodes[id.index()].parent;
        let node = &mut self.nodes[id.index()];
        let (total, doubts) = (node.total, node.doubts);
        *node = Node {
            name: std::mem::take(&mut node.name),
            parent,
            ..root
        };
        let change = i64::from(node.doubts) - i64::from(doubts);
        let now = node.total;
        if let Some(parent) = parent {
            self.uncount(parent, total);
            self.count(parent, now);
            self.add_doubts(parent, change);
        }
        for (identity, linked) in read.linked {
            let (size, links) = (linked.size, linked.links);
            let mut names: Vec<Name> = linked
                .into_names()
                .map(|name| Name {
                    directory: moved(name.directory),
                    ..name
                })
                .collect();
            // Counted in what was read: counted again among all its names.
            if let Some(first) = names.first() {
                self.uncount(first.directory, size);
            }
            let outside = self.unsettle(identity);
            // As many names here as on the disk: those outside went.
            if usize::try_from(links).unwrap_or(usize::MAX) > names.len() {
                names.extend(outside.into_iter().flat_map(Linked::into_names));
            }
            self.settle(identity, size, links, names);
        }
        if self.held_known {
            self.hold();
        }
        true
    }

    /// Forgets the names in `directories` of the files of several names:
    /// each is counted among those left.
    fn forget_names_in(&mut self, directories: &HashSet<NodeId>) {
        let touched: Vec<FileIdentity> = self
            .linked
            .iter()
            .filter(|(_, linked)| {
                linked
                    .names()
                    .any(|name| directories.contains(&name.directory))
            })
            .map(|(identity, _)| *identity)
            .collect();
        for identity in touched {
            if let Some(linked) = self.unsettle(identity) {
                let (size, links) = (linked.size, linked.links);
                let left = linked
                    .into_names()
                    .filter(|name| !directories.contains(&name.directory))
                    .collect();
                self.settle(identity, size, links, left);
            }
        }
    }

    /// The directory now at the path of `id`, itself unless it was replaced
    /// ([`Self::replace`]); `None` when there is none any more.
    pub(crate) fn successor(&self, id: NodeId) -> Option<NodeId> {
        self.names(id)?
            .iter()
            .try_fold(NodeId::ROOT, |parent, name| {
                self.children(parent)
                    .find(|child| self.node(*child).is_some_and(|node| node.name == *name))
            })
    }

    /// Records the directory `id` read: what it holds itself (`own`: its
    /// files and its own blocks), the names it lists of files that have
    /// several, whether an entry of it could not be read, and its
    /// subdirectories, which wait to be read. What it holds is added to it
    /// and to each ancestor. Nothing when `id` was read already.
    pub(crate) fn record(
        &mut self,
        id: NodeId,
        own: Size,
        linked: Vec<LinkedName>,
        incomplete: bool,
        children: Vec<Child>,
    ) -> Recorded {
        if self
            .node(id)
            .is_none_or(|node| node.state != NodeState::Pending)
        {
            tracing::error!(?id, "a directory recorded twice: kept as first read");
            return Recorded::default();
        }
        let first = self.nodes.len();
        let (Ok(first_child), Ok(count), Ok(_)) = (
            u32::try_from(first),
            u32::try_from(children.len()),
            u32::try_from(first + children.len()),
        ) else {
            // Four billion directories: this one stays pending, a doubt.
            tracing::error!(?id, "too many directories: one left unread");
            return Recorded::default();
        };
        let pending = children.iter().filter(|child| !child.other_mount).count();
        self.nodes.extend(children.into_iter().map(|child| Node {
            name: child.name,
            identity: child.identity,
            parent: Some(id),
            state: if child.other_mount {
                NodeState::OtherMount
            } else {
                NodeState::Pending
            },
            incomplete: false,
            total: Size::default(),
            held: 0,
            doubts: u32::from(!child.other_mount),
            first_child: 0,
            children: 0,
        }));
        let node = &mut self.nodes[id.index()];
        node.state = NodeState::Read;
        node.incomplete = incomplete;
        node.first_child = first_child;
        node.children = count;
        self.count(id, own);
        let mut added = own;
        let mut counted_before = 0;
        for name in linked {
            match self.meet(id, name) {
                Some(size) => added.add(size),
                None => counted_before += 1,
            }
        }
        // Its own doubt gives way to its pending subdirectories, and stays
        // when it is incomplete.
        let pending = i64::try_from(pending).unwrap_or(i64::MAX);
        self.add_doubts(id, pending - i64::from(!incomplete));
        Recorded {
            children: (first_child..first_child + count).map(NodeId).collect(),
            added,
            counted_before,
        }
    }

    /// The directory that counts the file `identity`, when it has several
    /// names.
    pub(crate) fn counted_in(&self, identity: FileIdentity) -> Option<NodeId> {
        self.linked
            .get(&identity)
            .map(|linked| linked.first.directory)
    }

    /// Records the directory `id` as not read: `state` says why. Its doubt
    /// stays, unless it is no doubt (gone).
    pub(crate) fn fail(&mut self, id: NodeId, state: NodeState) {
        let Some(node) = self.nodes.get_mut(id.index()) else {
            return;
        };
        if node.state != NodeState::Pending || matches!(state, NodeState::Pending | NodeState::Read)
        {
            return;
        }
        node.state = state;
        if !state.is_doubt() {
            self.add_doubts(id, -1);
        }
    }

    fn entry(&self, id: NodeId) -> Option<Entry> {
        let node = self.node(id)?;
        Some(Entry {
            id,
            name: node.name.clone(),
            state: node.state,
            total: node.total,
            held: self.held_known.then_some(node.held),
            partial: node.doubts > 0,
        })
    }

    /// The subdirectories of `id`.
    fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.node(id)
            .into_iter()
            .flat_map(|node| node.first_child..node.first_child.saturating_add(node.children))
            .map(NodeId)
    }

    /// The directory `id` and its subdirectories.
    pub(crate) fn view(&self, id: NodeId) -> Option<View> {
        Some(View {
            directory: self.entry(id)?,
            children: self
                .children(id)
                .filter_map(|child| self.entry(child))
                .collect(),
        })
    }

    /// The directories read, from the root (excluded), on the way `names`
    /// tells: up to the last of them, or to the one above the first that is
    /// not there or could not be read. `None` while one is still to be read.
    pub(crate) fn follow<'names>(
        &self,
        names: impl IntoIterator<Item = &'names OsStr>,
    ) -> Option<Vec<NodeId>> {
        let mut followed = Vec::new();
        let mut current = NodeId::ROOT;
        for name in names {
            if self.node(current)?.state == NodeState::Pending {
                return None;
            }
            let next = self.children(current).find_map(|id| {
                self.node(id)
                    .filter(|node| node.name == name)
                    .map(|node| (id, node.state))
            });
            match next {
                Some((id, NodeState::Read)) => {
                    followed.push(id);
                    current = id;
                }
                Some((_, NodeState::Pending)) => return None,
                Some(_) | None => break,
            }
        }
        Some(followed)
    }

    /// The names and identities from the root (excluded) down to `id`, when
    /// `id` was read: the way to open it again.
    pub(crate) fn read_lineage(&self, id: NodeId) -> Option<Vec<(OsString, FileIdentity)>> {
        if self.node(id)?.state != NodeState::Read {
            return None;
        }
        let mut lineage = self
            .lineage(id)
            .filter(|id| *id != NodeId::ROOT)
            .map(|id| {
                let node = self.node(id)?;
                Some((node.name.clone(), node.identity?))
            })
            .collect::<Option<Vec<_>>>()?;
        lineage.reverse();
        Some(lineage)
    }

    /// What the directory `id` was when listed; `None` for a mount never
    /// read.
    pub(crate) fn identity(&self, id: NodeId) -> Option<FileIdentity> {
        self.node(id)?.identity
    }

    /// The names of the subdirectories of `id`.
    pub(crate) fn child_names(&self, id: NodeId) -> Vec<OsString> {
        self.children(id)
            .filter_map(|child| self.node(child))
            .map(|child| child.name.clone())
            .collect()
    }

    /// Each directory below the root, at most `levels` below it: its path
    /// from the root, and what it takes on disk.
    pub(crate) fn folders(&self, levels: usize) -> Vec<(PathBuf, u64)> {
        let mut folders = Vec::new();
        let mut pending = vec![(NodeId::ROOT, PathBuf::new(), 0)];
        while let Some((above, path, level)) = pending.pop() {
            if level == levels {
                continue;
            }
            for id in self.children(above) {
                let Some(node) = self.node(id) else { continue };
                let path = path.join(&node.name);
                folders.push((path.clone(), node.total.allocated));
                pending.push((id, path, level + 1));
            }
        }
        folders
    }

    /// The names from the root (excluded) down to `id`.
    pub(crate) fn names(&self, id: NodeId) -> Option<Vec<OsString>> {
        self.node(id)?;
        let mut names: Vec<OsString> = self
            .lineage(id)
            .filter(|id| *id != NodeId::ROOT)
            .filter_map(|id| self.node(id).map(|node| node.name.clone()))
            .collect();
        names.reverse();
        Some(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(allocated: u64, files: u64) -> Size {
        Size {
            allocated,
            apparent: allocated / 2,
            files,
        }
    }

    fn directory(name: &str) -> Child {
        Child {
            name: name.into(),
            identity: Some(FileIdentity::new(1, u64::from(name.as_bytes()[0]))),
            other_mount: false,
        }
    }

    fn tree() -> Tree {
        Tree::new("root".into(), FileIdentity::new(1, 1))
    }

    /// Records `id` read whole or not, without a file of several names.
    fn record(
        tree: &mut Tree,
        id: NodeId,
        own: Size,
        incomplete: bool,
        children: Vec<Child>,
    ) -> Vec<NodeId> {
        tree.record(id, own, Vec::new(), incomplete, children)
            .children
    }

    fn total(tree: &Tree, id: NodeId) -> (u64, u64, bool) {
        let entry = tree.entry(id).unwrap();
        (entry.total.allocated, entry.total.files, entry.partial)
    }

    #[test]
    fn what_a_directory_holds_rises_to_the_root_and_its_doubts_settle() {
        let mut tree = tree();
        assert_eq!(total(&tree, NodeId::ROOT), (0, 0, true), "not read yet");
        let [a, b] = record(
            &mut tree,
            NodeId::ROOT,
            size(4, 1),
            false,
            vec![directory("a"), directory("b")],
        )
        .try_into()
        .unwrap();
        assert_eq!(total(&tree, NodeId::ROOT), (4, 1, true), "two left");
        let [c] = record(&mut tree, a, size(30, 3), false, vec![directory("c")])
            .try_into()
            .unwrap();
        record(&mut tree, b, size(200, 2), false, Vec::new());
        assert_eq!(total(&tree, NodeId::ROOT), (234, 6, true), "c left");
        assert_eq!(total(&tree, b), (200, 2, false));
        record(&mut tree, c, size(1000, 7), false, Vec::new());
        assert_eq!(total(&tree, NodeId::ROOT), (1234, 13, false));
        assert_eq!(total(&tree, a), (1030, 10, false));
        assert_eq!(tree.names(c).unwrap(), ["a", "c"]);
        assert_eq!(tree.names(NodeId::ROOT).unwrap(), Vec::<OsString>::new());
        let view = tree.view(NodeId::ROOT).unwrap();
        let names: Vec<&OsString> = view.children.iter().map(|child| &child.name).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(
            record(&mut tree, c, size(1, 1), false, Vec::new()),
            Vec::<NodeId>::new(),
            "read once"
        );
        assert_eq!(total(&tree, NodeId::ROOT), (1234, 13, false));
    }

    #[test]
    fn a_doubt_below_keeps_every_ancestor_partial() {
        let mut tree = tree();
        let [a, b] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a"), directory("b")],
        )
        .try_into()
        .unwrap();
        let [c] = record(&mut tree, a, size(0, 0), true, vec![directory("c")])
            .try_into()
            .unwrap();
        tree.fail(b, NodeState::Unreadable(io::ErrorKind::PermissionDenied));
        record(&mut tree, c, size(1, 1), false, Vec::new());
        assert_eq!(total(&tree, c), (1, 1, false));
        assert!(total(&tree, a).2, "an entry of a unread");
        assert!(total(&tree, b).2, "b unread");
        assert_eq!(tree.entry(NodeId::ROOT).unwrap().total.files, 1);
        assert!(total(&tree, NodeId::ROOT).2);
        assert_eq!(
            tree.entry(b).unwrap().state,
            NodeState::Unreadable(io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn another_mount_is_no_doubt_and_never_read() {
        let mut tree = tree();
        let [mounted] = record(
            &mut tree,
            NodeId::ROOT,
            size(8, 1),
            false,
            vec![Child {
                name: "mounted".into(),
                identity: None,
                other_mount: true,
            }],
        )
        .try_into()
        .unwrap();
        assert_eq!(total(&tree, NodeId::ROOT), (8, 1, false));
        assert_eq!(tree.entry(mounted).unwrap().state, NodeState::OtherMount);
        assert_eq!(tree.child_names(NodeId::ROOT), ["mounted"]);
        assert!(
            !tree.entry(mounted).unwrap().partial,
            "nothing of it is awaited"
        );
        assert_eq!(
            record(&mut tree, mounted, size(9, 9), false, Vec::new()),
            Vec::<NodeId>::new()
        );
        tree.fail(mounted, NodeState::Changed);
        assert_eq!(tree.entry(mounted).unwrap().state, NodeState::OtherMount);
        assert_eq!(total(&tree, NodeId::ROOT), (8, 1, false));
    }

    #[test]
    fn a_folder_gone_before_its_reading_is_no_doubt() {
        let mut tree = tree();
        let [gone, kept] = record(
            &mut tree,
            NodeId::ROOT,
            size(2, 1),
            false,
            vec![directory("gone"), directory("kept")],
        )
        .try_into()
        .unwrap();
        tree.fail(gone, NodeState::Gone);
        record(&mut tree, kept, size(3, 1), false, Vec::new());
        assert_eq!(total(&tree, NodeId::ROOT), (5, 2, false));
        assert_eq!(tree.entry(gone).unwrap().state, NodeState::Gone);
        tree.fail(gone, NodeState::Changed);
        assert_eq!(tree.entry(gone).unwrap().state, NodeState::Gone, "once");
        assert_eq!(total(&tree, NodeId::ROOT), (5, 2, false));
    }

    #[test]
    fn only_a_folder_read_is_opened_again_by_its_lineage() {
        let mut tree = tree();
        let [a] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a")],
        )
        .try_into()
        .unwrap();
        assert_eq!(tree.read_lineage(a), None, "not read yet");
        let [b] = record(&mut tree, a, size(0, 0), false, vec![directory("b")])
            .try_into()
            .unwrap();
        record(&mut tree, b, size(0, 0), false, Vec::new());
        let lineage = tree.read_lineage(b).unwrap();
        let names: Vec<&OsString> = lineage.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(lineage[1].1, FileIdentity::new(1, u64::from(b'b')));
        assert_eq!(tree.read_lineage(NodeId::ROOT), Some(Vec::new()));
        assert_eq!(tree.child_names(a), ["b"]);
    }

    #[test]
    fn a_way_is_followed_once_read_up_to_the_last_folder_still_there() {
        let mut tree = tree();
        let follow = |tree: &Tree, names: &[&str]| tree.follow(names.iter().map(OsStr::new));
        assert_eq!(follow(&tree, &[]), Some(Vec::new()));
        assert_eq!(follow(&tree, &["a"]), None, "the root not read yet");
        let [a, denied] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a"), directory("denied")],
        )
        .try_into()
        .unwrap();
        assert_eq!(follow(&tree, &["a", "b"]), None, "a not read yet");
        assert_eq!(follow(&tree, &["gone", "b"]), Some(Vec::new()));
        let [b] = record(&mut tree, a, size(0, 0), false, vec![directory("b")])
            .try_into()
            .unwrap();
        assert_eq!(follow(&tree, &["a", "b"]), None, "b not read yet");
        assert_eq!(follow(&tree, &["a", "gone"]), Some(vec![a]));
        record(&mut tree, b, size(0, 0), false, Vec::new());
        assert_eq!(follow(&tree, &["a", "b"]), Some(vec![a, b]));
        assert_eq!(follow(&tree, &["a", "b", "gone"]), Some(vec![a, b]));
        tree.fail(
            denied,
            NodeState::Unreadable(io::ErrorKind::PermissionDenied),
        );
        assert_eq!(follow(&tree, &["denied", "b"]), Some(Vec::new()));
    }

    /// The file `name`, one of several, of 100 blocks' worth.
    fn linked(name: &str) -> LinkedName {
        LinkedName {
            identity: FileIdentity::new(1, 1000),
            name: name.into(),
            size: size(100, 0),
            links: 2,
        }
    }

    /// The tree of `a` and `b` read in the order `first_a` says, each
    /// listing one name of the same file.
    fn two_names(first_a: bool) -> (Tree, NodeId, NodeId) {
        let mut tree = tree();
        let [a, b] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a"), directory("b")],
        )
        .try_into()
        .unwrap();
        let mut read = |id, own| {
            let name = vec![linked("shared")];
            tree.record(id, own, name, false, Vec::new())
        };
        let (first, second) = if first_a {
            (read(a, size(1, 1)), read(b, size(20, 1)))
        } else {
            (read(b, size(20, 1)), read(a, size(1, 1)))
        };
        assert_eq!(first.counted_before, 0);
        assert_eq!(second.counted_before, 1);
        let mut added = first.added;
        added.add(second.added);
        assert_eq!(added, tree.entry(NodeId::ROOT).unwrap().total, "added once");
        (tree, a, b)
    }

    #[test]
    fn a_file_of_two_names_is_counted_in_the_same_folder_whichever_is_read_first() {
        for first_a in [true, false] {
            let (tree, a, b) = two_names(first_a);
            assert_eq!(total(&tree, a), (101, 1, false), "a first: {first_a}");
            assert_eq!(total(&tree, b), (20, 1, false), "a first: {first_a}");
            assert_eq!(total(&tree, NodeId::ROOT), (121, 2, false));
            assert_eq!(tree.counted_in(linked("shared").identity), Some(a));
        }
    }

    #[test]
    fn names_are_compared_by_their_whole_path_not_by_their_folder() {
        let mut tree = tree();
        let [a] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a")],
        )
        .try_into()
        .unwrap();
        // `a/z`, then `a/b/shared`: before it, though deeper.
        let read = tree.record(
            a,
            size(0, 1),
            vec![linked("z")],
            false,
            vec![directory("b")],
        );
        let b = read.children[0];
        assert_eq!(tree.counted_in(linked("z").identity), Some(a));
        tree.record(b, size(0, 1), vec![linked("shared")], false, Vec::new());
        assert_eq!(tree.counted_in(linked("z").identity), Some(b));
        assert_eq!(total(&tree, b), (100, 1, false));
        assert_eq!(total(&tree, a), (100, 2, false), "still once");
    }

    #[test]
    fn a_file_grown_between_two_of_its_names_leaves_no_remainder_behind() {
        let mut tree = tree();
        let [a, b] = record(
            &mut tree,
            NodeId::ROOT,
            size(0, 0),
            false,
            vec![directory("a"), directory("b")],
        )
        .try_into()
        .unwrap();
        tree.record(b, size(0, 1), vec![linked("shared")], false, Vec::new());
        let grown = LinkedName {
            size: size(900, 0),
            ..linked("shared")
        };
        tree.record(a, size(0, 1), vec![grown], false, Vec::new());
        assert_eq!(total(&tree, b), (0, 1, false));
        assert_eq!(total(&tree, NodeId::ROOT), (100, 2, false));
    }

    /// The folder `b`, read again on its own: `children` below it.
    fn read_again(name: &str, own: Size, linked: Vec<LinkedName>, children: Vec<Child>) -> Tree {
        let identity = directory(name).identity.unwrap();
        let mut tree = Tree::new(name.into(), identity);
        tree.record(NodeId::ROOT, own, linked, false, children);
        tree
    }

    #[test]
    fn a_folder_read_again_replaces_what_it_held_up_to_the_root() {
        let mut tree = tree();
        let [a, b] = record(
            &mut tree,
            NodeId::ROOT,
            size(4, 1),
            false,
            vec![directory("a"), directory("b")],
        )
        .try_into()
        .unwrap();
        record(&mut tree, a, size(30, 3), false, Vec::new());
        let [kept, gone] = record(
            &mut tree,
            b,
            size(200, 2),
            false,
            vec![directory("kept"), directory("gone")],
        )
        .try_into()
        .unwrap();
        record(&mut tree, kept, size(1000, 7), false, Vec::new());
        tree.fail(gone, NodeState::Changed);
        assert_eq!(total(&tree, NodeId::ROOT), (1234, 13, true));

        let mut read = read_again("b", size(50, 1), Vec::new(), vec![directory("kept")]);
        let [inner] = record(
            &mut read,
            NodeId(1),
            size(600, 2),
            false,
            vec![directory("inner")],
        )
        .try_into()
        .unwrap();
        record(&mut read, inner, size(7, 1), false, Vec::new());
        assert!(tree.replace(b, read));
        assert_eq!(total(&tree, b), (657, 4, false));
        assert_eq!(total(&tree, a), (30, 3, false), "untouched");
        assert_eq!(total(&tree, NodeId::ROOT), (691, 8, false), "no doubt left");
        let now = tree.successor(kept).unwrap();
        assert_ne!(now, kept);
        assert_eq!(total(&tree, now), (607, 3, false));
        assert_eq!(tree.child_names(now), ["inner"]);
        let inner = tree.children(now).next().unwrap();
        assert_eq!(tree.names(inner).unwrap(), ["b", "kept", "inner"]);
        assert_eq!(tree.successor(gone), None);
        let late = read_again("kept", size(9, 9), Vec::new(), Vec::new());
        assert!(!tree.replace(kept, late), "replaced itself since");
        assert_eq!(total(&tree, NodeId::ROOT), (691, 8, false));
        assert_eq!([a, b].map(|id| tree.successor(id)), [Some(a), Some(b)]);
    }

    #[test]
    fn a_folder_that_is_another_one_replaces_nothing() {
        let (mut tree, a, _) = two_names(true);
        let other = read_again("z", size(9, 9), Vec::new(), Vec::new());
        assert!(!tree.replace(a, other));
        let unread = Tree::new("a".into(), directory("a").identity.unwrap());
        assert!(!tree.replace(a, unread), "never read");
        assert_eq!(total(&tree, a), (101, 1, false));
        assert_eq!(total(&tree, NodeId::ROOT), (121, 2, false));
    }

    #[test]
    fn a_file_named_inside_and_outside_stays_counted_once_when_either_is_read_again() {
        for first_a in [true, false] {
            for (folder, own) in [("a", size(1, 1)), ("b", size(20, 1))] {
                let (mut tree, a, b) = two_names(first_a);
                let id = if folder == "a" { a } else { b };
                let read = read_again(folder, own, vec![linked("shared")], Vec::new());
                assert!(tree.replace(id, read));
                assert_eq!(total(&tree, a), (101, 1, false), "{folder} read again");
                assert_eq!(total(&tree, b), (20, 1, false), "{folder} read again");
                assert_eq!(total(&tree, NodeId::ROOT), (121, 2, false));
            }
        }
    }

    #[test]
    fn a_file_whose_first_name_went_is_counted_under_the_next_one() {
        let (mut tree, a, b) = two_names(true);
        let read = |name, own, linked| read_again(name, own, linked, Vec::new());
        assert!(tree.replace(a, read("a", size(1, 0), Vec::new())));
        assert_eq!(total(&tree, a), (1, 0, false));
        assert_eq!(total(&tree, b), (120, 1, false));
        assert_eq!(total(&tree, NodeId::ROOT), (121, 1, false));
        assert_eq!(tree.counted_in(linked("shared").identity), Some(b));
        // Back, larger: its size as last read, where it is counted again.
        let grown = LinkedName {
            size: size(900, 0),
            ..linked("shared")
        };
        assert!(tree.replace(a, read("a", size(1, 1), vec![grown])));
        assert_eq!(total(&tree, a), (901, 1, false));
        assert_eq!(total(&tree, b), (20, 1, false));
        // Gone from both: forgotten.
        assert!(tree.replace(a, read("a", size(1, 0), Vec::new())));
        assert!(tree.replace(b, read("b", size(20, 0), Vec::new())));
        assert_eq!(total(&tree, NodeId::ROOT), (21, 0, false));
        assert_eq!(tree.counted_in(linked("shared").identity), None);
    }

    /// The file `number`, of `allocated` bytes and `links` names, met as
    /// `name`.
    fn name_of(number: u64, name: &str, allocated: u64, links: u64) -> LinkedName {
        LinkedName {
            identity: FileIdentity::new(2, number),
            name: name.into(),
            size: size(allocated, 0),
            links,
        }
    }

    fn freed(tree: &Tree, id: NodeId) -> u64 {
        tree.entry(id).unwrap().freed().unwrap()
    }

    /// `root/a/c` and `root/b`, holding 1, 20, 300 and 4000 bytes of their
    /// own, with the names given of files that have several.
    fn holding(names: [Vec<LinkedName>; 4]) -> (Tree, [NodeId; 4]) {
        let [in_root, in_a, in_c, in_b] = names;
        let mut tree = tree();
        let children = vec![directory("a"), directory("b")];
        let read = tree.record(NodeId::ROOT, size(1, 0), in_root, false, children);
        let [a, b] = read.children.try_into().unwrap();
        let read = tree.record(a, size(20, 0), in_a, false, vec![directory("c")]);
        let [c] = read.children.try_into().unwrap();
        tree.record(c, size(300, 0), in_c, false, Vec::new());
        tree.record(b, size(4000, 0), in_b, false, Vec::new());
        tree.hold();
        (tree, [NodeId::ROOT, a, c, b])
    }

    #[test]
    fn removing_a_folder_frees_a_file_only_with_all_its_names() {
        let name = |name, links| vec![name_of(1, name, 50_000, links)];
        let none = Vec::new;
        for (case, names, expected) in [
            (
                "no file of several names",
                [none(), none(), none(), none()],
                [4321, 320, 300, 4000],
            ),
            (
                "in two folders side by side",
                [none(), name("x", 2), none(), name("x", 2)],
                [54_321, 320, 300, 4000],
            ),
            (
                "both in one folder",
                [
                    none(),
                    none(),
                    [name("x", 2), name("y", 2)].concat(),
                    none(),
                ],
                [54_321, 50_320, 50_300, 4000],
            ),
            (
                "in a folder and in its subfolder",
                [none(), name("x", 2), name("x", 2), none()],
                [54_321, 50_320, 300, 4000],
            ),
            (
                "three, two of them below one folder",
                [none(), name("x", 3), name("x", 3), name("x", 3)],
                [54_321, 320, 300, 4000],
            ),
            (
                "one outside the analysis",
                [none(), none(), name("x", 3), name("x", 3)],
                [4321, 320, 300, 4000],
            ),
        ] {
            let (tree, folders) = holding(names);
            assert_eq!(folders.map(|id| freed(&tree, id)), expected, "{case}");
        }
    }

    #[test]
    fn what_a_removal_frees_is_unknown_until_told() {
        let (mut tree, a, _) = two_names(true);
        assert_eq!(tree.entry(a).unwrap().freed(), None);
        let again = read_again("a", size(1, 1), vec![linked("shared")], Vec::new());
        assert!(tree.replace(a, again));
        assert_eq!(tree.entry(a).unwrap().freed(), None, "read again");
    }

    /// The numbers of a fixed seed (xorshift), below `bound`.
    fn numbers(mut state: u64) -> impl FnMut(usize) -> usize {
        move |bound| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
        }
    }

    #[test]
    fn what_folders_free_is_what_counting_the_names_below_each_gives() {
        const FOLDERS: usize = 60;
        const FILES: u64 = 200;
        let mut next = numbers(0x9E37_79B9_7F4A_7C15);
        // Each folder below an earlier one; each file with one to five
        // names, some of them not met.
        let parents: Vec<usize> = (1..FOLDERS).map(&mut next).collect();
        let files: Vec<(u64, u64, Vec<usize>)> = (0..FILES)
            .map(|number| {
                let names: Vec<usize> = (0..=next(4)).map(|_| next(FOLDERS)).collect();
                let unseen = u64::from(next(4) == 0);
                let links = u64::try_from(names.len()).unwrap() + unseen;
                (1000 + number * number, links, names)
            })
            .collect();
        let mut tree = tree();
        let mut ids = vec![None; FOLDERS];
        ids[0] = Some(NodeId::ROOT);
        for index in 0..FOLDERS {
            let below: Vec<usize> = (1..FOLDERS)
                .filter(|child| parents[child - 1] == index)
                .collect();
            let children = below.iter().map(|child| Child {
                name: format!("d{child}").into(),
                ..directory("d")
            });
            let mut linked = Vec::new();
            for (number, (allocated, links, names)) in (0..).zip(&files) {
                for (place, _) in names.iter().enumerate().filter(|(_, at)| **at == index) {
                    linked.push(name_of(
                        number,
                        &format!("{number}-{place}"),
                        *allocated,
                        *links,
                    ));
                }
            }
            let own = size(u64::try_from(index).unwrap(), 0);
            let read = tree.record(ids[index].unwrap(), own, linked, false, children.collect());
            for (child, id) in below.into_iter().zip(read.children) {
                ids[child] = Some(id);
            }
        }
        tree.hold();
        let is_below = |mut index: usize, folder: usize| {
            while index > folder {
                index = parents[index - 1];
            }
            index == folder
        };
        for (folder, id) in ids.into_iter().enumerate() {
            let own: usize = (0..FOLDERS).filter(|index| is_below(*index, folder)).sum();
            let whole: u64 = files
                .iter()
                .filter(|(_, links, names)| {
                    let below = names.iter().filter(|at| is_below(**at, folder)).count();
                    u64::try_from(below).unwrap() == *links
                })
                .map(|(allocated, ..)| allocated)
                .sum();
            assert_eq!(
                freed(&tree, id.unwrap()),
                u64::try_from(own).unwrap() + whole,
                "folder {folder}"
            );
        }
    }

    #[test]
    fn what_folders_free_is_told_again_once_one_is_read_again() {
        let (mut tree, a, b) = two_names(true);
        tree.hold();
        assert_eq!([a, b].map(|id| freed(&tree, id)), [1, 20]);
        // Its name in `a` went, removed or moved away: `b`, not read since,
        // still says two.
        let read = |name, own, linked| read_again(name, own, linked, Vec::new());
        assert!(tree.replace(a, read("a", size(1, 0), Vec::new())));
        assert_eq!([a, b].map(|id| freed(&tree, id)), [1, 20]);
        assert_eq!(freed(&tree, NodeId::ROOT), 21);
        let alone = LinkedName {
            links: 1,
            ..linked("shared")
        };
        assert!(tree.replace(b, read("b", size(20, 1), vec![alone])));
        assert_eq!([a, b].map(|id| freed(&tree, id)), [1, 120]);
        assert_eq!(freed(&tree, NodeId::ROOT), 121);
    }

    #[test]
    fn a_folder_read_again_tells_what_the_new_ones_below_it_free() {
        let name = |name, links| vec![name_of(1, name, 50_000, links)];
        let (mut tree, [root, a, _, b]) =
            holding([Vec::new(), Vec::new(), name("x", 2), name("x", 2)]);
        // `a` now holds `d/e`, its name of the file in `e`, `d` naming twice
        // another one.
        let mut read = read_again("a", size(20, 0), Vec::new(), vec![directory("d")]);
        let twice = vec![name_of(2, "y", 700_000, 2), name_of(2, "z", 700_000, 2)];
        let below = read.record(NodeId(1), size(300, 0), twice, false, vec![directory("e")]);
        read.record(
            below.children[0],
            size(6, 0),
            name("x", 2),
            false,
            Vec::new(),
        );
        assert!(tree.replace(a, read));
        let [d] = tree.children(a).collect::<Vec<_>>().try_into().unwrap();
        let [e] = tree.children(d).collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(
            [root, a, d, e, b].map(|id| freed(&tree, id)),
            [754_327, 700_326, 700_306, 6, 4000]
        );
    }
}
