//! The tree of the directories an analysis met, and what they hold: each
//! node keeps the total of its whole subtree, kept up to date as directories
//! are read, so that a view of a directory costs only its children. A file
//! of several names is counted once, under the first of them by path: the
//! same whatever the order the directories are read in.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;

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
    /// The root of another mount: never entered, it adds nothing.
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
    /// Some of what it holds could not be read, or not yet.
    pub partial: bool,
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
}

/// A name of a file, in the directory that lists it.
#[derive(Debug)]
struct Name {
    directory: NodeId,
    name: OsString,
}

/// A file of several names: what it takes, counted in the directory of the
/// first of its names met, by path.
#[derive(Debug)]
struct Linked {
    size: Size,
    first: Name,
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
/// parent.
#[derive(Debug)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    /// The files of several names met.
    linked: HashMap<FileIdentity, Linked>,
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
                doubts: 1,
                first_child: 0,
                children: 0,
            }],
            linked: HashMap::new(),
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
                    first: met,
                },
            );
            return Some(linked.size);
        };
        if self.path_of(&met) < self.path_of(&known.first) {
            // As counted: a file that grew meanwhile leaves no remainder.
            let (size, counter) = (known.size, known.first.directory);
            self.uncount(counter, size);
            self.count(id, size);
            if let Some(known) = self.linked.get_mut(&linked.identity) {
                known.first = met;
            }
        }
        None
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
}
