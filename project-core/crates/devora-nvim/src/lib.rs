//! How the embedded Neovim prompt editor is started (ADR-010): the program, its arguments and its environment. The
//! UI owns the process and its RPC channel; the core decides what runs.
//!
//! The editor runs the config vendored in [`RUNTIME_DIR`], never the user's, in directories of Devora's own: the
//! user's config made the embedded editor fragile (a plugin manager and parsers under their data directory, plugins
//! that act on startup, messages that block on prompts).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The vendored runtime files' directory, in the app bundle's `Resources` and in this crate.
pub const RUNTIME_DIR: &str = "neovim";
/// The vendored config, run with `-u` in place of the user's.
const INIT: &str = "init.lua";
/// Devora's side of the RPC protocol, loaded before the config.
const HOST: &str = "host.lua";

/// The XDG base directories pointed at Devora's own, so nothing the editor reads or writes is the user's Neovim's.
///
/// The editor's own child processes inherit them too (a `:!git` would miss `~/.config/git`), accepted for a prompt
/// editor: Neovim reads them only at startup, so restoring them afterwards would move its `stdpath()`s.
const XDG_HOMES: [(&str, &str); 4] = [
    ("XDG_CONFIG_HOME", "config"),
    ("XDG_DATA_HOME", "data"),
    ("XDG_STATE_HOME", "state"),
    ("XDG_CACHE_HOME", "cache"),
];

/// Inherited variables that would make the editor something else than the vendored one:
/// - `NVIM` and `NVIM_LISTEN_ADDRESS`, inherited from a terminal inside Neovim, make flatten.nvim-style plugins hand
///   the buffer to that parent Neovim and exit;
/// - `NVIM_APPNAME` moves the XDG directories under another name;
/// - `VIMINIT` and `MYVIMRC` name another config;
/// - `VIM` and `VIMRUNTIME` would pair this Neovim with another version's runtime files.
const REMOVED: [&str; 7] = [
    "NVIM",
    "NVIM_LISTEN_ADDRESS",
    "NVIM_APPNAME",
    "VIMINIT",
    "MYVIMRC",
    "VIM",
    "VIMRUNTIME",
];

/// The host plugin's path, for `--cmd` to read: a path inside an Ex command would go through its parsing (`%`, `#`,
/// `|`, spaces), and the installed app's has a space in it.
const HOST_VARIABLE: &str = "DEVORA_NVIM_HOST";

/// Which clipboard the editor's `+` and `*` registers are: the vendored config keeps one of its own unless told to use
/// the system's, so that a test or a script running it never writes to the clipboard of the Mac it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    System,
    Private,
}

/// What tells the vendored config to use the system's clipboard.
const SYSTEM_CLIPBOARD_VARIABLE: &str = "DEVORA_NVIM_SYSTEM_CLIPBOARD";

/// What the UI starts: `program` with `args`, in its own environment plus `env` and less `env_remove`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

/// The spawn spec for an editor whose config, data, state and cache live under `home` (a directory of Devora's own,
/// created by Neovim as it needs it).
///
/// `resources_dir` is the app bundle's `Resources`, where the bundler copies [`RUNTIME_DIR`] and Neovim; outside a
/// bundle (a development run, a test) the files come from this crate. `search_path` is the `PATH` that [`program`]
/// falls back to.
pub fn spawn_spec(
    resources_dir: Option<&Path>,
    home: &Path,
    search_path: Option<&OsStr>,
    clipboard: Clipboard,
) -> Result<SpawnSpec, String> {
    let runtime = runtime_dir(resources_dir)?;
    let path = |name: &str| runtime.join(name).display().to_string();
    Ok(SpawnSpec {
        program: program(resources_dir, search_path)?,
        args: vec![
            "--embed".into(),
            // Before anything else runs: `nomore`, since a `-- More --` prompt blocks every RPC request, and Neovim
            // stuck at one on its way out ignores EOF and SIGTERM.
            "--cmd".into(),
            "let g:devora_embedded = 1 | set nomore".into(),
            "--cmd".into(),
            format!("lua dofile(vim.env.{HOST_VARIABLE}); vim.env.{HOST_VARIABLE} = nil"),
            "-u".into(),
            path(INIT),
        ],
        env: XDG_HOMES
            .iter()
            .map(|(key, dir)| (key.to_string(), home.join(dir).display().to_string()))
            .chain([(HOST_VARIABLE.to_string(), path(HOST))])
            .chain(
                (clipboard == Clipboard::System)
                    .then(|| (SYSTEM_CLIPBOARD_VARIABLE.to_string(), "1".to_string())),
            )
            .collect(),
        env_remove: REMOVED.iter().map(|key| key.to_string()).collect(),
    })
}

/// Where the bundler puts Neovim, under the app bundle's `Resources`.
const BUNDLED_PROGRAM: &str = "bundled-apps/nvim/bin/nvim";

/// The one place that decides which `nvim` the editor runs: the bundle's, which is the version the vendored config is
/// written for. Outside a bundle (a development run, a test) it is the first on `search_path`, where mise puts the
/// same pinned version.
pub fn program(
    resources_dir: Option<&Path>,
    search_path: Option<&OsStr>,
) -> Result<PathBuf, String> {
    let bundled = resources_dir.map(|dir| dir.join(BUNDLED_PROGRAM));
    if let Some(bundled) = bundled.filter(|path| is_executable(path)) {
        return Ok(bundled);
    }
    search_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("nvim"))
        .find(|candidate| is_executable(candidate))
        .ok_or_else(|| "Neovim (`nvim`) is neither in the app bundle nor on PATH".to_string())
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn runtime_dir(resources_dir: Option<&Path>) -> Result<PathBuf, String> {
    let bundled = resources_dir.map(|dir| dir.join(RUNTIME_DIR));
    if let Some(dir) = bundled.as_ref().filter(|dir| dir.join(INIT).is_file()) {
        return Ok(dir.clone());
    }
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join(RUNTIME_DIR);
    if checkout.join(INIT).is_file() {
        return Ok(checkout);
    }
    Err(format!(
        "the prompt editor's Neovim config isn't at {}",
        bundled.unwrap_or(checkout).display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_the_app_asks_for_the_system_clipboard() {
        let resources = tempfile::tempdir().unwrap();
        let bundled = resources.path().join(BUNDLED_PROGRAM);
        fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        make_executable(&bundled);
        let home = tempfile::tempdir().unwrap();
        let asks = |clipboard| {
            spawn_spec(Some(resources.path()), home.path(), None, clipboard)
                .unwrap()
                .env
                .contains(&(SYSTEM_CLIPBOARD_VARIABLE.to_string(), "1".to_string()))
        };

        assert!(asks(Clipboard::System));
        assert!(!asks(Clipboard::Private));
    }

    #[test]
    fn the_bundled_runtime_wins_over_the_checkout() {
        let resources = tempfile::tempdir().unwrap();
        let bundled = resources.path().join(RUNTIME_DIR);
        fs::create_dir(&bundled).unwrap();
        fs::write(bundled.join(INIT), "").unwrap();

        assert_eq!(runtime_dir(Some(resources.path())).unwrap(), bundled);
    }

    #[test]
    fn outside_a_bundle_the_runtime_comes_from_the_checkout() {
        let resources = tempfile::tempdir().unwrap();

        let dir = runtime_dir(Some(resources.path())).unwrap();

        assert!(dir.join(INIT).is_file() && dir.join(HOST).is_file());
    }

    #[test]
    fn the_program_is_the_first_executable_nvim_on_the_path() {
        let dirs = tempfile::tempdir().unwrap();
        let [empty, not_executable, first, second] =
            ["empty", "not-executable", "first", "second"].map(|name| dirs.path().join(name));
        for dir in [&empty, &not_executable, &first, &second] {
            fs::create_dir(dir).unwrap();
        }
        fs::write(not_executable.join("nvim"), "").unwrap();
        for dir in [&first, &second] {
            make_executable(&dir.join("nvim"));
        }
        let path = std::env::join_paths([&empty, &not_executable, &first, &second]).unwrap();

        assert_eq!(program(None, Some(&path)).unwrap(), first.join("nvim"));
    }

    #[test]
    fn without_nvim_on_the_path_the_error_says_so() {
        let empty = tempfile::tempdir().unwrap();

        let error = program(None, Some(empty.path().as_os_str())).unwrap_err();

        assert!(error.contains("`nvim`"), "{error}");
    }

    #[test]
    fn the_bundled_program_wins_over_the_path() {
        let resources = tempfile::tempdir().unwrap();
        let bundled = resources.path().join(BUNDLED_PROGRAM);
        fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        make_executable(&bundled);
        let on_path = tempfile::tempdir().unwrap();
        make_executable(&on_path.path().join("nvim"));

        let program = program(Some(resources.path()), Some(on_path.path().as_os_str())).unwrap();

        assert_eq!(program, bundled);
    }

    /// Marks an empty file executable; it is never run, so the "Text file busy" race `devora-test-programs` guards
    /// against can't happen.
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
