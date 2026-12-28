//! Finds out how much space each folder takes, by looking at every file in it once.
use std::cmp::Ordering::{Equal, Less};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

/// Files smaller than this are counted together, because there can be millions of them.
const SMALL: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Folder,
    File,
    /// All the small files of a folder together.
    Small,
}

/// A folder with everything in it, or a file.
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: Box<str>,
    pub kind: Kind,
    /// Folders in it that couldn't be read, itself included.
    pub unread: u32,
    /// The space it takes on the disk, in bytes.
    pub size: u64,
    /// How many files and folders are in it.
    pub items: u64,
    /// The last change to anything in it, in seconds since 1970.
    pub modified: i64,
    /// Largest first.
    pub kids: Vec<Node>,
}

impl Node {
    /// Adds up what is in it. Its parts have to be complete already.
    pub fn close(&mut self) {
        for k in &self.kids {
            self.size += k.size;
            self.items += k.items + u64::from(k.kind != Kind::Small);
            self.unread += k.unread;
            self.modified = self.modified.max(k.modified);
        }
        self.kids.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        self.kids.shrink_to_fit();
    }
}

/// How far a scan is. Also the way to stop it.
#[derive(Debug, Default)]
pub struct Progress {
    pub items: AtomicU64,
    pub bytes: AtomicU64,
    pub stop: AtomicBool,
    /// A folder it is looking at.
    pub at: Mutex<String>,
}

struct Queue {
    todo: Vec<(PathBuf, usize)>,
    busy: usize,
}

/// One of the names of a file that has several.
struct Link {
    file: (u64, u64),
    /// The position of the folder it is in.
    folder: usize,
    name: Box<str>,
    size: u64,
    modified: i64,
}

struct Scan<'a> {
    progress: &'a Progress,
    queue: Mutex<Queue>,
    wake: Condvar,
    /// Every folder after the one it is in, with the position of that one.
    found: Mutex<Vec<(usize, Node)>>,
    links: Mutex<Vec<Link>>,
    /// Files with several names take their space only once.
    linked: Mutex<HashSet<(u64, u64)>>,
    skip: HashSet<PathBuf>,
    device: u64,
}

/// Counts each file with several names at the first of them by path, so that every scan gives
/// the same sizes no matter which thread saw which name first.
fn share_out(found: &mut [(usize, Node)], mut links: Vec<Link>) {
    fn way(found: &[(usize, Node)], mut at: usize) -> Vec<&str> {
        let mut v = Vec::new();
        while at > 0 {
            v.push(&*found[at].1.name);
            at = found[at].0;
        }
        v.reverse();
        v
    }
    links.sort_unstable_by_key(|l| l.file);
    let mut owners = Vec::new();
    for same in links.chunk_by(|a, b| a.file == b.file) {
        let mut first = 0;
        for i in 1..same.len() {
            let (a, b) = (&same[i], &same[first]);
            let order = if a.folder == b.folder { Equal } else { way(found, a.folder).cmp(&way(found, b.folder)) };
            if order.then_with(|| a.name.cmp(&b.name)) == Less {
                first = i;
            }
        }
        owners.extend((0..same.len()).map(|i| i == first));
    }
    for (l, owner) in links.into_iter().zip(owners) {
        let kids = &mut found[l.folder].1.kids;
        if owner && l.size >= SMALL {
            kids.push(Node { name: l.name, kind: Kind::File, size: l.size, modified: l.modified, ..Default::default() });
            continue;
        }
        let at = kids.iter().position(|k| k.kind == Kind::Small).unwrap_or_else(|| {
            kids.push(Node { kind: Kind::Small, ..Default::default() });
            kids.len() - 1
        });
        let small = &mut kids[at];
        small.items += 1;
        small.size += if owner { l.size } else { 0 };
        small.modified = small.modified.max(l.modified);
    }
}

/// Scans a folder without leaving its disk. `None` when it was stopped.
pub fn run(root: &Path, progress: &Progress) -> Option<Node> {
    let meta = std::fs::metadata(root).ok();
    let mut first = Node { name: root.to_string_lossy().into(), ..Default::default() };
    first.size = meta.as_ref().map_or(0, space);
    let scan = Scan {
        progress,
        queue: Mutex::new(Queue { todo: vec![(root.into(), 0)], busy: 0 }),
        wake: Condvar::new(),
        found: Mutex::new(vec![(0, first)]),
        links: Mutex::default(),
        linked: Mutex::default(),
        skip: other_disks(root),
        device: meta.as_ref().map_or(0, |m| identity(m).0),
    };
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| scan.work());
        }
    });
    if progress.stop.load(Ordering::Relaxed) {
        return None;
    }
    // Folders come after the one they are in, so from the end each is complete when it is added.
    let mut found = scan.found.into_inner().unwrap();
    share_out(&mut found, scan.links.into_inner().unwrap());
    while found.len() > 1 {
        let (parent, mut n) = found.pop()?;
        n.close();
        found[parent].1.kids.push(n);
    }
    let mut n = found.pop()?.1;
    n.close();
    Some(n)
}

impl Scan<'_> {
    fn work(&self) {
        loop {
            let mut q = self.queue.lock().unwrap();
            let (path, me) = loop {
                if self.progress.stop.load(Ordering::Relaxed) {
                    self.wake.notify_all();
                    return;
                }
                if let Some(job) = q.todo.pop() {
                    q.busy += 1;
                    break job;
                }
                if q.busy == 0 {
                    self.wake.notify_all();
                    return;
                }
                q = self.wake.wait(q).unwrap();
            };
            drop(q);
            let folders = self.folder(&path, me);
            let mut q = self.queue.lock().unwrap();
            q.busy -= 1;
            // This thread takes one of them itself. Waking the others for nothing is slow.
            let wake = folders.len() > 1 || (q.busy == 0 && q.todo.is_empty() && folders.is_empty());
            q.todo.extend(folders);
            drop(q);
            if wake {
                self.wake.notify_all();
            }
        }
    }

    /// Looks at one folder, and returns the folders in it.
    fn folder(&self, path: &Path, me: usize) -> Vec<(PathBuf, usize)> {
        if let Ok(mut at) = self.progress.at.try_lock() {
            *at = path.to_string_lossy().into();
        }
        let list = match std::fs::read_dir(path) {
            Ok(l) => l,
            // Something deleted during the scan is no problem.
            Err(e) => {
                self.found.lock().unwrap()[me].1.unread += u32::from(e.kind() != std::io::ErrorKind::NotFound);
                return Vec::new();
            }
        };
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut small = Node { kind: Kind::Small, ..Default::default() };
        let (mut items, mut bytes) = (0, 0);
        let mut links = Vec::new();
        for e in list.flatten() {
            // This doesn't follow links.
            let Ok(meta) = e.metadata() else { continue };
            let mut n = Node { size: space(&meta), modified: modified(&meta), ..Default::default() };
            if meta.is_dir() {
                let path = e.path();
                if self.skip.contains(&path) || self.elsewhere(&meta) {
                    continue;
                }
                n.name = e.file_name().to_string_lossy().into();
                bytes += n.size;
                folders.push((path, n));
            } else {
                if shared(&meta) {
                    let file = identity(&meta);
                    if self.linked.lock().unwrap().insert(file) {
                        bytes += n.size;
                    }
                    items += 1;
                    links.push(Link { file, folder: me, name: e.file_name().to_string_lossy().into(), size: n.size, modified: n.modified });
                    continue;
                }
                bytes += n.size;
                if n.size >= SMALL {
                    n.name = e.file_name().to_string_lossy().into();
                    n.kind = Kind::File;
                    files.push(n);
                } else {
                    small.size += n.size;
                    small.items += 1;
                    small.modified = small.modified.max(n.modified);
                }
            }
            items += 1;
        }
        if small.items > 0 {
            files.push(small);
        }
        if !links.is_empty() {
            self.links.lock().unwrap().extend(links);
        }
        self.progress.items.fetch_add(items, Ordering::Relaxed);
        self.progress.bytes.fetch_add(bytes, Ordering::Relaxed);
        let mut found = self.found.lock().unwrap();
        found[me].1.kids = files;
        folders
            .into_iter()
            .map(|(path, n)| {
                found.push((me, n));
                (path, found.len() - 1)
            })
            .collect()
    }

    /// Linux knows beforehand which folders are other disks.
    fn elsewhere(&self, meta: &std::fs::Metadata) -> bool {
        cfg!(not(any(target_os = "linux", windows))) && identity(meta).0 != self.device
    }
}

#[cfg(unix)]
mod system {
    use std::fs::Metadata;
    use std::os::unix::fs::MetadataExt;

    /// The space on the disk, which is less than the length for files with holes.
    pub fn space(m: &Metadata) -> u64 {
        m.blocks() * 512
    }

    pub fn identity(m: &Metadata) -> (u64, u64) {
        (m.dev(), m.ino())
    }

    pub fn shared(m: &Metadata) -> bool {
        m.nlink() > 1
    }

    pub fn modified(m: &Metadata) -> i64 {
        m.mtime()
    }
}

#[cfg(not(unix))]
mod system {
    use std::fs::Metadata;

    pub fn space(m: &Metadata) -> u64 {
        if m.is_dir() { 0 } else { m.len() }
    }

    pub fn identity(_: &Metadata) -> (u64, u64) {
        (0, 0)
    }

    pub fn shared(_: &Metadata) -> bool {
        false
    }

    pub fn modified(m: &Metadata) -> i64 {
        let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        t.map_or(0, |d| d.as_secs() as i64)
    }
}
use system::{identity, modified, shared, space};

/// Folders where something else is mounted: other disks, the network, and folders shown twice.
fn other_disks(root: &Path) -> HashSet<PathBuf> {
    if !cfg!(target_os = "linux") {
        return HashSet::new();
    }
    let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mounts = mounts(&text);
    let ours = mounts.iter().rev().filter(|(_, at)| root.starts_with(at)).max_by_key(|(_, at)| at.as_os_str().len()).map(|m| m.0.clone());
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| identity(&m).0);
    let here = device(root);
    // Parts of one btrfs disk are mounted separately, but still belong to it.
    let part = |from: &str, at: &Path| from.starts_with('/') && Some(from) == ours.as_deref() && device(at) != here;
    mounts.into_iter().filter(|(from, at)| at != root && at.starts_with(root) && !part(from, at)).map(|m| m.1).collect()
}

/// What is mounted, and where.
fn mounts(text: &str) -> Vec<(String, PathBuf)> {
    // Spaces and a few others are written as octal numbers.
    let plain = |s: &str| [("\\040", " "), ("\\011", "\t"), ("\\012", "\n"), ("\\134", "\\")].iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b));
    text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(from, rest)| Some((plain(from), PathBuf::from(plain(rest.split(' ').next()?))))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn kid<'a>(n: &'a Node, name: &str) -> &'a Node {
        n.kids.iter().find(|k| &*k.name == name).unwrap_or_else(|| panic!("no {name} in {n:?}"))
    }

    #[test]
    fn folders_are_added_up_and_sorted() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("little")).unwrap();
        fs::create_dir_all(p.join("big/deep/deeper")).unwrap();
        fs::create_dir_all(p.join("empty")).unwrap();
        fs::write(p.join("little/a"), vec![1; 2 << 20]).unwrap();
        fs::write(p.join("big/one"), vec![1; 3 << 20]).unwrap();
        fs::write(p.join("big/deep/deeper/two"), vec![1; 5 << 20]).unwrap();
        for i in 0..3 {
            fs::write(p.join(format!("big/note{i}")), vec![1; 5000]).unwrap();
        }
        let progress = Progress::default();
        let n = run(p, &progress).unwrap();
        assert_eq!(n.kids.iter().map(|k| &*k.name).collect::<Vec<_>>(), ["big", "little", "empty"]);
        let big = kid(&n, "big");
        assert_eq!((big.items, n.items, n.unread), (7, 11, 0));
        assert_eq!(kid(big, "deep").kids[0].kids[0].kind, Kind::File);
        let small = big.kids.iter().find(|k| k.kind == Kind::Small).unwrap();
        assert_eq!(small.items, 3);
        assert!(big.size >= (8 << 20) + 15_000 && big.size < 9 << 20, "{}", big.size);
        assert_eq!(n.size, progress.bytes.load(Ordering::Relaxed) + space(&fs::metadata(p).unwrap()));
        assert_eq!(n.items, progress.items.load(Ordering::Relaxed));
        // Nothing gets lost between a folder and what is in it.
        assert!(n.kids.iter().map(|k| k.size).sum::<u64>() <= n.size);

        progress.stop.store(true, Ordering::Relaxed);
        assert!(run(p, &progress).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_counted_twice_or_followed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir(p.join("a")).unwrap();
        fs::write(p.join("a/file"), vec![1; 4 << 20]).unwrap();
        fs::hard_link(p.join("a/file"), p.join("a/again")).unwrap();
        // A link to the folder it is in would never end.
        std::os::unix::fs::symlink(p, p.join("a/loop")).unwrap();
        let n = run(p, &Progress::default()).unwrap();
        assert!(n.size >= 4 << 20 && n.size < 5 << 20, "{}", n.size);
        assert_eq!(n.items, 4);
        // The first by path counts it, in every scan.
        for name in ["b", "Z"] {
            fs::create_dir(p.join(name)).unwrap();
            fs::hard_link(p.join("a/file"), p.join(name).join("other")).unwrap();
        }
        for _ in 0..20 {
            let n = run(p, &Progress::default()).unwrap();
            assert!(n.size < 5 << 20 && kid(&n, "Z").size >= 4 << 20 && kid(&n, "a").size < 1 << 20, "{n:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_folder_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("closed");
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
        // An administrator can read it anyway.
        let expected = u32::from(fs::read_dir(&p).is_err());
        let n = run(d.path(), &Progress::default()).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(n.unread, expected);
    }

    #[test]
    fn mounts_are_read() {
        let v = mounts("/dev/sda1 / ext4 rw 0 0\n//nas/x /mnt/my\\040files cifs rw 0 0\n");
        assert_eq!(v, [("/dev/sda1".to_string(), PathBuf::from("/")), ("//nas/x".to_string(), PathBuf::from("/mnt/my files"))]);
    }
}
