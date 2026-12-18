//! The file handling both inventories share, sections' and templates': a scope's folder of one file per entry, named
//! after it, which is either a regular file Devora stores or a symlink to a file the user keeps elsewhere (relative
//! when the file is inside the scope's directory, as a profile's clones are). The folder is the whole inventory:
//! nothing else lists it.
//!
//! Devora edits only what it stores: a linked file is read, never written, since writing into a profile's clone would
//! make the repository updater skip it. Renaming or re-pointing a link changes the link, never its target.
//!
//! Names are compared after NFC normalization and a case fold, since macOS's disk ignores case and hands names back
//! decomposed while Linux's doesn't: "Intro" and "intro" are one entry everywhere.
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// The size over which the UI warns about an entry: a budget, not a refusal.
pub const BUDGET: u64 = 8 * 1024;
/// The most of an entry that is ever read, so that a mistaken link can't put a large file into every launch.
pub const READ_LIMIT: u64 = 256 * 1024;
pub const NAME_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Stored,
    /// The file the link points at, as an absolute path.
    Linked(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    /// The content's size in bytes, when it can be read.
    pub size: Option<u64>,
    /// Why the entry can't be used, when it can't: its file is missing, too large, or not text.
    pub problem: Option<String>,
}

/// One kind of entry: the folder a scope keeps them in, their files' extension, and what the messages call one.
pub(crate) struct Inventory {
    pub folder: &'static str,
    pub extension: &'static str,
    pub noun: &'static str,
}

impl Inventory {
    /// The inventory of a scope whose directory is `root`: a profile's folder, or the global config file's directory.
    pub(crate) fn folder(&self, root: &Path) -> PathBuf {
        root.join(self.folder)
    }

    /// Whether `name` can name an entry: it is its file's name, so it must work as one.
    pub(crate) fn check_name(&self, name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err(format!("A {} needs a name.", self.noun));
        }
        if name.trim() != name {
            return Err(format!(
                "A {}'s name can't start or end with a space.",
                self.noun
            ));
        }
        if name.starts_with('.') {
            return Err(format!("A {}'s name can't start with a dot.", self.noun));
        }
        if name.contains(['/', ':', '\0']) || name.chars().any(char::is_control) {
            return Err(format!(
                "A {}'s name can't contain a slash, a colon or a control character.",
                self.noun
            ));
        }
        // A file name is at most 255 bytes, which 100 characters outside ASCII can exceed.
        if name.chars().count() > NAME_LIMIT || self.file_name(name).len() > 255 {
            return Err(format!(
                "A {}'s name can be at most {NAME_LIMIT} characters long, fewer in some scripts.",
                self.noun
            ));
        }
        Ok(())
    }

    /// The scope's entries, by name.
    pub(crate) fn list(&self, folder: &Path) -> Result<Vec<Entry>, String> {
        let mut entries: Vec<Entry> = self
            .files(folder)?
            .into_iter()
            .map(|(name, path)| describe(name, &path))
            .collect();
        entries.sort_by_key(|entry| key(&entry.name));
        Ok(entries)
    }

    /// The name an entry has on disk, for a name that matches it.
    pub(crate) fn find(&self, folder: &Path, name: &str) -> Result<Option<String>, String> {
        let wanted = key(name);
        Ok(self
            .files(folder)?
            .into_iter()
            .map(|(found, _)| found)
            .find(|found| key(found) == wanted))
    }

    /// An entry's content, as it goes into the instructions.
    pub(crate) fn read(&self, folder: &Path, name: &str) -> Result<String, String> {
        let path = self.existing(folder, name)?;
        read_content(&path)
    }

    /// Writes a stored entry, creating it when there is none by that name.
    pub(crate) fn save(&self, folder: &Path, name: &str, content: &str) -> Result<(), String> {
        self.check_name(name)?;
        let path = match self.find(folder, name)? {
            Some(found) => {
                let path = self.file(folder, &found);
                if is_link(&path) {
                    return Err(format!(
                        "\"{found}\" is a linked file, which Devora doesn't edit."
                    ));
                }
                path
            }
            None => self.file(folder, name),
        };
        fs::create_dir_all(folder)
            .map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
        let mut temp = tempfile::NamedTempFile::new_in(folder)
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        std::io::Write::write_all(&mut temp, content.as_bytes())
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        temp.persist(&path)
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        Ok(())
    }

    /// Links an entry to a file the user keeps, creating it, or re-pointing a linked one.
    pub(crate) fn link(&self, folder: &Path, name: &str, target: &Path) -> Result<(), String> {
        self.check_name(name)?;
        if !target.is_absolute() {
            return Err(format!("{} isn't an absolute path.", target.display()));
        }
        let path = match self.find(folder, name)? {
            Some(found) => {
                let path = self.file(folder, &found);
                if !is_link(&path) {
                    return Err(format!(
                        "\"{found}\" is stored by Devora, not a linked file."
                    ));
                }
                path
            }
            None => self.file(folder, name),
        };
        fs::create_dir_all(folder)
            .map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
        // Made beside it and renamed over it, so the entry is never missing while it's re-pointed.
        let temp = folder.join(format!(".{}.link", uuid_like()));
        std::os::unix::fs::symlink(written_target(folder, target), &temp)
            .map_err(|e| format!("Couldn't link {}: {e}", target.display()))?;
        fs::rename(&temp, &path).map_err(|e| {
            let _ = fs::remove_file(&temp);
            format!("Couldn't link {}: {e}", target.display())
        })
    }

    /// Renames an entry: its file, or its link (never the link's target).
    pub(crate) fn rename(&self, folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
        self.check_name(new_name)?;
        let from = self.existing(folder, name)?;
        if let Some(other) = self.find(folder, new_name)? {
            if key(&other) != key(name) {
                return Err(format!(
                    "There's already a {} named \"{other}\".",
                    self.noun
                ));
            }
        }
        // rename(2) moves a link itself, and within its folder, so a relative one still points where it did.
        fs::rename(&from, self.file(folder, new_name))
            .map_err(|e| format!("Couldn't rename \"{name}\": {e}"))
    }

    /// The first step of a rename that a stop can't break: `new_name` gets the entry's content (a stored entry's copy,
    /// or a linked one's link to the same file), and the old one stays until the caller removes it, once everything
    /// that names it has followed. A `new_name` that already has the same content is a rename resumed, and left as it
    /// is; one with other content is refused. Accepted: a rename onto an unrelated entry that happens to hold the same
    /// text merges the two (the old name's users move to it and the old name goes), which renders every agent the same,
    /// rather than marking renames in flight.
    pub(crate) fn copy(&self, folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
        self.check_name(new_name)?;
        let from = self.existing(folder, name)?;
        if let Some(other) = self.find(folder, new_name)? {
            if self.read(folder, &other)? == self.read(folder, name)? {
                return Ok(());
            }
            return Err(format!(
                "There's already a {} named \"{other}\".",
                self.noun
            ));
        }
        let to = self.file(folder, new_name);
        if is_link(&from) {
            // The link itself, as written, so a relative one still points where it did.
            let target = fs::read_link(&from)
                .map_err(|e| format!("Couldn't read the link \"{name}\": {e}"))?;
            return std::os::unix::fs::symlink(target, &to)
                .map_err(|e| format!("Couldn't copy \"{name}\": {e}"));
        }
        self.save(folder, new_name, &read_content(&from)?)
    }

    /// Removes an entry: its file, or its link (never the link's target).
    pub(crate) fn remove(&self, folder: &Path, name: &str) -> Result<(), String> {
        let path = self.existing(folder, name)?;
        fs::remove_file(&path).map_err(|e| format!("Couldn't remove \"{name}\": {e}"))
    }

    fn file(&self, folder: &Path, name: &str) -> PathBuf {
        folder.join(self.file_name(name))
    }

    fn file_name(&self, name: &str) -> String {
        format!("{name}.{}", self.extension)
    }

    fn existing(&self, folder: &Path, name: &str) -> Result<PathBuf, String> {
        match self.find(folder, name)? {
            Some(found) => Ok(self.file(folder, &found)),
            None => Err(format!("There's no {} named \"{name}\".", self.noun)),
        }
    }

    /// The entries' names and paths, from the folder's files of the kind's extension, and links to files; none when the folder doesn't exist.
    fn files(&self, folder: &Path) -> Result<Vec<(String, PathBuf)>, String> {
        let read = match fs::read_dir(folder) {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(format!("Couldn't read {}: {e}", folder.display())),
        };
        let mut found = vec![];
        for item in read {
            let item = item.map_err(|e| format!("Couldn't read {}: {e}", folder.display()))?;
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Some(stem) = name.strip_suffix(&format!(".{}", self.extension)) else {
                continue;
            };
            let metadata = fs::symlink_metadata(&path)
                .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
            if metadata.is_file() || metadata.file_type().is_symlink() {
                found.push((stem.nfc().collect(), path));
            }
        }
        Ok(found)
    }
}

/// What a name is compared by.
pub fn key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// A file's content as an entry linked to it would read, before it's linked, by the same rules.
pub fn read_file(path: &Path) -> Result<String, String> {
    read_content(path)
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn describe(name: String, path: &Path) -> Entry {
    let kind = match fs::read_link(path) {
        Ok(target) => Kind::Linked(resolve(path, &target)),
        Err(_) => Kind::Stored,
    };
    let (size, problem) = match read_content(path) {
        Ok(content) => (Some(content.len() as u64), None),
        Err(problem) => (fs::metadata(path).ok().map(|m| m.len()), Some(problem)),
    };
    Entry {
        name,
        kind,
        size,
        problem,
    }
}

fn read_content(path: &Path) -> Result<String, String> {
    let shown = match fs::read_link(path) {
        Ok(target) => resolve(path, &target),
        Err(_) => path.to_path_buf(),
    };
    let missing = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{} is missing.", shown.display()),
        _ => format!("Couldn't read {}: {e}", shown.display()),
    };
    // Opening a FIFO or a device would block or never end, and this read runs at every agent's turn end.
    if !fs::metadata(path).map_err(missing)?.is_file() {
        return Err(format!("{} isn't a regular file.", shown.display()));
    }
    let opened = fs::File::open(path).map_err(missing)?;
    let mut bytes = vec![];
    opened
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Couldn't read {}: {e}", shown.display()))?;
    if bytes.len() as u64 > READ_LIMIT {
        return Err(format!(
            "{} is larger than {} KB.",
            shown.display(),
            READ_LIMIT / 1024
        ));
    }
    String::from_utf8(bytes).map_err(|_| format!("{} isn't text (UTF-8).", shown.display()))
}

/// A link's target as an absolute path: a relative one is from the link's folder.
fn resolve(link: &Path, target: &Path) -> PathBuf {
    let joined = link.parent().unwrap_or(Path::new("/")).join(target);
    let mut resolved = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    resolved
}

/// What a new link holds: relative when the file is inside the scope's directory, so the scope can move as a whole.
fn written_target(folder: &Path, target: &Path) -> PathBuf {
    match folder
        .parent()
        .and_then(|root| target.strip_prefix(root).ok())
    {
        Some(inside) => Path::new("..").join(inside),
        None => target.to_path_buf(),
    }
}

fn uuid_like() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}
