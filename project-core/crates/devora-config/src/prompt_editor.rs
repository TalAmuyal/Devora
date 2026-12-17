//! The Neovim prompt editor's settings that the core checks before the editor sees them.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::config::expand_tilde;

/// The word list `zg` adds to: empty for Devora's own (the vendored config's default).
pub const SPELL_FILE_KEY: &str = "agent.prompt-editor-spell-file";

/// The word list `setting` names, `None` for Devora's own, or why it can't be one. Checked here so that a bad path
/// shows in Settings while the editor keeps Devora's list, rather than failing as Neovim reads it.
pub fn spell_file(setting: &str) -> Result<Option<PathBuf>, String> {
    let setting = setting.trim();
    if setting.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(expand_tilde(setting)?);
    if !path.is_absolute() {
        return Err("Give the spell file's full path, starting with / or ~/.".into());
    }
    // 'spellfile' is a comma-separated list, and Neovim reads a word list only by this ending.
    if setting.contains(',') {
        return Err("A spell file's path can't contain a comma.".into());
    }
    if let Some(refused) = path
        .to_string_lossy()
        .chars()
        .find(|&c| !neovim_takes_in_a_file_name(c))
    {
        return Err(format!(
            "Neovim can't take a spell file's path with {refused:?} in it."
        ));
    }
    if !setting.ends_with(".utf-8.add") {
        return Err("A spell file's name must end in .utf-8.add, such as en.utf-8.add.".into());
    }
    let folder = path.parent().unwrap_or(Path::new("/"));
    if !folder.is_dir() {
        return Err(format!("Its folder, {}, doesn't exist.", folder.display()));
    }
    if !writable(folder) || (path.exists() && !writable(&path)) {
        return Err("Devora can't write to it, so zg couldn't add a word.".into());
    }
    Ok(Some(path))
}

/// The characters Neovim takes in a 'spellfile' (macOS's default 'isfname', and a space), measured with the bundled
/// `nvim`: setting one outside them raises E474.
fn neovim_takes_in_a_file_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || !c.is_ascii() || " /.-_+#$%~=@:".contains(c)
}

fn writable(path: &Path) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a valid NUL-terminated string for the duration of the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn empty_is_devoras_own_list() {
        assert_eq!(spell_file("  "), Ok(None));
    }

    #[test]
    fn a_word_list_in_an_existing_folder_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my notés: v2/en.utf-8.add");
        fs::create_dir(path.parent().unwrap()).unwrap();

        assert_eq!(spell_file(path.to_str().unwrap()), Ok(Some(path)));
    }

    #[test]
    fn each_path_neovim_would_refuse_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().display();
        for (setting, problem) in [
            ("spell/en.utf-8.add".to_string(), "full path"),
            (format!("{folder}/en.add"), "must end in .utf-8.add"),
            (format!("{folder}/a,b.utf-8.add"), "comma"),
            (format!("{folder}/missing/en.utf-8.add"), "doesn't exist"),
            (
                format!("{folder}/Dropbox (Personal)/en.utf-8.add"),
                "with '(' in it",
            ),
            (format!("{folder}/x[1]/en.utf-8.add"), "with '[' in it"),
            (format!("{folder}/a'b&c/en.utf-8.add"), "with '\\'' in it"),
        ] {
            let error = spell_file(&setting).unwrap_err();
            assert!(error.contains(problem), "{setting}: {error}");
        }
    }

    #[test]
    fn a_folder_it_cant_write_to_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();

        let result = spell_file(dir.path().join("en.utf-8.add").to_str().unwrap());

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.unwrap_err().contains("can't write"));
    }
}
