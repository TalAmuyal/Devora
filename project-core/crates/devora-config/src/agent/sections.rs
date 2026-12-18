//! A scope's inventory of prompt sections (ADR-012): the `sections/` folder of a profile, or of the global config's
//! directory, holding one Markdown file per entry, named after it (`<name>.md`), as `inventory` keeps them.
use super::inventory::Inventory;
use std::path::{Path, PathBuf};

pub use super::inventory::{key, read_file};

/// The size over which the UI warns about an entry: a budget, not a refusal.
pub const BUDGET: u64 = 8 * 1024;
/// The most of an entry that is ever read, so that a mistaken link can't put a large file into every launch.
pub const READ_LIMIT: u64 = 256 * 1024;
pub const NAME_LIMIT: usize = 100;
const SECTIONS: Inventory = Inventory {
    folder: "sections",
    extension: "md",
    noun: "section",
};

/// The inventory of a scope whose directory is `root`: a profile's folder, or the global config file's directory.
pub fn folder(root: &Path) -> PathBuf {
    SECTIONS.folder(root)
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

/// Whether `name` can name an entry: it is its file's name, so it must work as one.
pub fn check_name(name: &str) -> Result<(), String> {
    SECTIONS.check_name(name)
}

/// The scope's entries, by name.
pub fn list(folder: &Path) -> Result<Vec<Entry>, String> {
    SECTIONS.list(folder)
}

/// The name an entry has on disk, for a name that matches it.
pub fn find(folder: &Path, name: &str) -> Result<Option<String>, String> {
    SECTIONS.find(folder, name)
}

/// An entry's content, as it goes into the instructions.
pub fn read(folder: &Path, name: &str) -> Result<String, String> {
    SECTIONS.read(folder, name)
}

/// Writes a stored entry, creating it when there is none by that name.
pub fn save(folder: &Path, name: &str, content: &str) -> Result<(), String> {
    SECTIONS.save(folder, name, content)
}

/// Links an entry to a file the user keeps, creating it, or re-pointing a linked one.
pub fn link(folder: &Path, name: &str, target: &Path) -> Result<(), String> {
    SECTIONS.link(folder, name, target)
}

/// Renames an entry: its file, or its link (never the link's target).
pub fn rename(folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
    SECTIONS.rename(folder, name, new_name)
}

/// Removes an entry: its file, or its link (never the link's target).
pub fn remove(folder: &Path, name: &str) -> Result<(), String> {
    SECTIONS.remove(folder, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn is_link(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
    }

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
