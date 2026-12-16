//! A scope's inventory of prompt sections (ADR-012): the `sections/` folder of a profile, or of the global config's
//! directory, holding one Markdown file per entry, named after it (`<name>.md`).
//!
//! An entry Devora stores is a regular file there; one the user keeps elsewhere is a symlink there to that file
//! (relative when the file is inside the scope's directory, as a profile's clones are). The folder is the whole
//! inventory: nothing else lists it.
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
const FOLDER: &str = "sections";
const EXTENSION: &str = "md";

/// The inventory of a scope whose directory is `root`: a profile's folder, or the global config file's directory.
pub fn folder(root: &Path) -> PathBuf {
    root.join(FOLDER)
}

/// The global inventory, beside the global config file.
pub fn global_folder(global_config: &Path) -> PathBuf {
    folder(global_config.parent().unwrap_or(Path::new(".")))
}

// The Markdown files of the repository's `prompt-sections/` directory, as build.rs lists them.
include!(concat!(env!("OUT_DIR"), "/builtin_sections.rs"));

/// The built-in sections Devora ships, in name order: each its name and its text.
/// They are read-only, and no agent links one: a template is what refers to a section.
pub fn builtins() -> impl Iterator<Item = (&'static str, &'static str)> {
    BUILTIN.iter().copied()
}

/// A built-in section's text, for a name that matches one.
pub fn builtin(name: &str) -> Option<&'static str> {
    let wanted = key(name);
    BUILTIN
        .iter()
        .find(|(found, _)| key(found) == wanted)
        .map(|(_, text)| *text)
}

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

/// What a name is compared by.
pub fn key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// Whether `name` can name an entry: it is its file's name, so it must work as one.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("A section needs a name.".into());
    }
    if name.trim() != name {
        return Err("A section's name can't start or end with a space.".into());
    }
    if name.starts_with('.') {
        return Err("A section's name can't start with a dot.".into());
    }
    if name.contains(['/', ':', '\0']) || name.chars().any(char::is_control) {
        return Err(
            "A section's name can't contain a slash, a colon or a control character.".into(),
        );
    }
    // A file name is at most 255 bytes, which 100 characters outside ASCII can exceed.
    if name.chars().count() > NAME_LIMIT || file_name(name).len() > 255 {
        return Err(format!(
            "A section's name can be at most {NAME_LIMIT} characters long, fewer in some scripts."
        ));
    }
    Ok(())
}

/// The scope's entries, by name.
pub fn list(folder: &Path) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<Entry> = files(folder)?
        .into_iter()
        .map(|(name, path)| describe(name, &path))
        .collect();
    entries.sort_by_key(|entry| key(&entry.name));
    Ok(entries)
}

/// The name an entry has on disk, for a name that matches it.
pub fn find(folder: &Path, name: &str) -> Result<Option<String>, String> {
    let wanted = key(name);
    Ok(files(folder)?
        .into_iter()
        .map(|(found, _)| found)
        .find(|found| key(found) == wanted))
}

/// An entry's content, as it goes into the instructions.
pub fn read(folder: &Path, name: &str) -> Result<String, String> {
    let path = existing(folder, name)?;
    read_content(&path)
}

/// A file's content as an entry linked to it would read, before it's linked, by the same rules.
pub fn read_file(path: &Path) -> Result<String, String> {
    read_content(path)
}

/// Writes a stored entry, creating it when there is none by that name.
pub fn save(folder: &Path, name: &str, content: &str) -> Result<(), String> {
    check_name(name)?;
    let path = match find(folder, name)? {
        Some(found) => {
            let path = file(folder, &found);
            if is_link(&path) {
                return Err(format!(
                    "\"{found}\" is a linked file, which Devora doesn't edit."
                ));
            }
            path
        }
        None => file(folder, name),
    };
    fs::create_dir_all(folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)
        .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    std::io::Write::write_all(&mut temp, content.as_bytes())
        .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    temp.persist(&path)
        .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    Ok(())
}

/// Links an entry to a file the user keeps, creating it, or re-pointing a linked one.
pub fn link(folder: &Path, name: &str, target: &Path) -> Result<(), String> {
    check_name(name)?;
    if !target.is_absolute() {
        return Err(format!("{} isn't an absolute path.", target.display()));
    }
    let path = match find(folder, name)? {
        Some(found) => {
            let path = file(folder, &found);
            if !is_link(&path) {
                return Err(format!(
                    "\"{found}\" is stored by Devora, not a linked file."
                ));
            }
            path
        }
        None => file(folder, name),
    };
    fs::create_dir_all(folder).map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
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
pub fn rename(folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
    check_name(new_name)?;
    let from = existing(folder, name)?;
    if let Some(other) = find(folder, new_name)? {
        if key(&other) != key(name) {
            return Err(format!("There's already a section named \"{other}\"."));
        }
    }
    // rename(2) moves a link itself, and within its folder, so a relative one still points where it did.
    fs::rename(&from, file(folder, new_name))
        .map_err(|e| format!("Couldn't rename \"{name}\": {e}"))
}

/// Removes an entry: its file, or its link (never the link's target).
pub fn remove(folder: &Path, name: &str) -> Result<(), String> {
    let path = existing(folder, name)?;
    fs::remove_file(&path).map_err(|e| format!("Couldn't remove \"{name}\": {e}"))
}

fn file(folder: &Path, name: &str) -> PathBuf {
    folder.join(file_name(name))
}

fn file_name(name: &str) -> String {
    format!("{name}.{EXTENSION}")
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn existing(folder: &Path, name: &str) -> Result<PathBuf, String> {
    match find(folder, name)? {
        Some(found) => Ok(file(folder, &found)),
        None => Err(format!("There's no section named \"{name}\".")),
    }
}

/// The entries' names and paths, from the folder's `.md` files and links; none when the folder doesn't exist.
fn files(folder: &Path) -> Result<Vec<(String, PathBuf)>, String> {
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
        let Some(stem) = name.strip_suffix(&format!(".{EXTENSION}")) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let folder = folder(root.path());
        (root, folder)
    }

    #[test]
    fn a_stored_entry_is_listed_read_and_rewritten_in_place() {
        let (_root, folder) = scope();
        save(
            &folder,
            "How I review",
            "## How I review\n\nFirst read it whole.\n",
        )
        .unwrap();
        save(
            &folder,
            "how i review",
            "## How I review\n\nThen line by line.\n",
        )
        .unwrap();
        let listed = list(&folder).unwrap();
        assert_eq!(
            listed.len(),
            1,
            "a name differing only in case is the same entry"
        );
        assert_eq!(listed[0].name, "How I review");
        assert_eq!(listed[0].kind, Kind::Stored);
        assert_eq!(
            read(&folder, "HOW I REVIEW").unwrap(),
            "## How I review\n\nThen line by line.\n"
        );
    }

    #[test]
    fn a_composed_and_a_decomposed_name_are_one_entry() {
        let (_root, folder) = scope();
        save(&folder, "Caf\u{e9}", "composed").unwrap();
        assert_eq!(
            find(&folder, "Cafe\u{301}").unwrap().as_deref(),
            Some("Caf\u{e9}")
        );
        save(&folder, "Cafe\u{301}", "decomposed").unwrap();
        assert_eq!(list(&folder).unwrap().len(), 1);
        assert_eq!(read(&folder, "café").unwrap(), "decomposed");
    }

    #[test]
    fn a_linked_entry_is_read_through_but_never_written_and_stays_a_link() {
        let (root, folder) = scope();
        let kept = root.path().join("repos/team-notes/GUIDELINES.md");
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        fs::write(&kept, "# Guidelines\n").unwrap();
        link(&folder, "Team guidelines", &kept).unwrap();

        assert_eq!(
            fs::read_link(folder.join("Team guidelines.md")).unwrap(),
            Path::new("../repos/team-notes/GUIDELINES.md"),
            "a file inside the scope's directory is linked relatively"
        );
        let listed = list(&folder).unwrap();
        assert_eq!(listed[0].kind, Kind::Linked(kept.clone()));
        assert_eq!(listed[0].size, Some(13));
        assert_eq!(read(&folder, "team guidelines").unwrap(), "# Guidelines\n");

        assert!(save(&folder, "Team guidelines", "overwritten").is_err());
        rename(&folder, "Team guidelines", "Guidelines").unwrap();
        assert!(
            is_link(&folder.join("Guidelines.md")),
            "a renamed link is still a link"
        );
        assert_eq!(read(&folder, "Guidelines").unwrap(), "# Guidelines\n");

        let elsewhere = root.path().join("other.md");
        fs::write(&elsewhere, "other").unwrap();
        link(&folder, "Guidelines", &elsewhere).unwrap();
        assert!(is_link(&folder.join("Guidelines.md")));
        assert_eq!(read(&folder, "Guidelines").unwrap(), "other");

        remove(&folder, "Guidelines").unwrap();
        assert_eq!(
            fs::read_to_string(&kept).unwrap(),
            "# Guidelines\n",
            "the kept file is left as it was"
        );
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "other");
        assert!(list(&folder).unwrap().is_empty());
    }

    #[test]
    fn a_link_outside_the_scope_is_absolute() {
        let (_root, folder) = scope();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("rules.md");
        fs::write(&kept, "rules").unwrap();
        link(&folder, "Rules", &kept).unwrap();
        assert_eq!(fs::read_link(folder.join("Rules.md")).unwrap(), kept);
    }

    #[test]
    fn an_entry_that_cant_be_used_says_why() {
        let (root, folder) = scope();
        let gone = root.path().join("gone.md");
        link(&folder, "Gone", &gone).unwrap();
        let large = root.path().join("large.md");
        fs::write(&large, vec![b'a'; READ_LIMIT as usize + 1]).unwrap();
        link(&folder, "Large", &large).unwrap();
        let binary = root.path().join("binary.md");
        fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        link(&folder, "Binary", &binary).unwrap();
        let fifo = root.path().join("fifo.md");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        link(&folder, "Fifo", &fifo).unwrap();

        let problems: Vec<_> = list(&folder)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.name, entry.problem.unwrap()))
            .collect();
        assert_eq!(
            problems,
            [
                (
                    "Binary".to_string(),
                    format!("{} isn't text (UTF-8).", binary.display())
                ),
                (
                    "Fifo".to_string(),
                    format!("{} isn't a regular file.", fifo.display())
                ),
                (
                    "Gone".to_string(),
                    format!("{} is missing.", gone.display())
                ),
                (
                    "Large".to_string(),
                    format!("{} is larger than 256 KB.", large.display())
                ),
            ]
        );
        assert!(read(&folder, "Gone").is_err());
    }

    #[test]
    fn a_rename_onto_another_entry_and_a_bad_name_are_refused() {
        let (_root, folder) = scope();
        save(&folder, "One", "1").unwrap();
        save(&folder, "Two", "2").unwrap();
        assert_eq!(
            rename(&folder, "One", "two").unwrap_err(),
            "There's already a section named \"Two\"."
        );
        rename(&folder, "One", "ONE").unwrap();
        assert_eq!(
            find(&folder, "one").unwrap().as_deref(),
            Some("ONE"),
            "a change of case alone is a rename"
        );
        for bad in [
            "",
            " Lead",
            ".hidden",
            "a/b",
            "a:b",
            &"x".repeat(NAME_LIMIT + 1),
            // 100 characters of 3 bytes each: within the count, over the file system's 255 bytes.
            &"\u{3042}".repeat(NAME_LIMIT),
        ] {
            assert!(save(&folder, bad, "x").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_missing_folder_is_an_empty_inventory() {
        let (_root, folder) = scope();
        assert!(list(&folder).unwrap().is_empty());
        assert_eq!(find(&folder, "Any").unwrap(), None);
    }

    #[test]
    fn the_built_in_sections_have_valid_distinct_names_and_text() {
        let sections: Vec<(&str, &str)> = builtins().collect();
        assert!(
            !sections.is_empty(),
            "the repository's prompt-sections/ directory holds some"
        );
        for (name, text) in &sections {
            check_name(name).unwrap_or_else(|why| panic!("{name}: {why}"));
            assert!(!text.trim().is_empty(), "{name} has text");
            assert_eq!(builtin(name), Some(*text));
        }
        // In order by what names are compared by, with no two of one name.
        let keys: Vec<String> = sections.iter().map(|(name, _)| key(name)).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(keys, sorted);
        assert_eq!(
            builtin("MEMORY").map(|_| ()),
            builtin("Memory").map(|_| ()),
            "names match as everywhere"
        );
        assert_eq!(builtin("None such"), None);
    }
}
