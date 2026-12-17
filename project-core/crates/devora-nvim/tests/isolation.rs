//! The spawn spec against a real Neovim, headless: it runs the vendored config in Devora's own directories, whatever
//! the user's Neovim setup, from a bundle whose path has a space in it as the installed app's does. Skipped where there
//! is no `nvim` on `PATH`, except in CI.

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn the_editor_runs_the_vendored_config_in_devoras_directories() {
    let path = std::env::var_os("PATH");
    let nvim = match devora_nvim::program(None, path.as_deref()) {
        Ok(nvim) => nvim,
        // CI has mise's pinned nvim, so there a missing one is a failure, never a skip.
        Err(error) if std::env::var_os("CI").is_some() => panic!("{error}"),
        Err(_) => {
            eprintln!("skipped: no nvim on PATH");
            return;
        }
    };
    let user_home = tempfile::tempdir().unwrap();
    let user_config = user_home.path().join(".config/nvim");
    fs::create_dir_all(&user_config).unwrap();
    let marker = user_home.path().join("user-config-ran");
    fs::write(
        user_config.join("init.lua"),
        format!("vim.fn.writefile({{}}, {:?})", marker.display().to_string()),
    )
    .unwrap();
    let devora_home = tempfile::tempdir().unwrap();
    let report = devora_home.path().join("report");
    let app = tempfile::tempdir().unwrap();
    let resources = app.path().join("Devora Sapphire.app/Contents/Resources");
    let bundled = resources.join(devora_nvim::RUNTIME_DIR);
    fs::create_dir_all(&bundled).unwrap();
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(devora_nvim::RUNTIME_DIR),
        &bundled,
    );
    let spec = devora_nvim::spawn_spec(
        Some(&resources),
        devora_home.path(),
        path.as_deref(),
        devora_nvim::Clipboard::Private,
    )
    .unwrap();
    assert_eq!(spec.program, nvim);

    let mut command = Command::new(&spec.program);
    // Headless rather than embedded, so that Neovim runs its `-c` commands without a UI attached.
    command
        .args(
            spec.args
                .iter()
                .map(|arg| if arg == "--embed" { "--headless" } else { arg }),
        )
        .args(["-c", &report_command(&report), "-c", "qa!"])
        .env("HOME", user_home.path())
        .env("NVIM", "/tmp/parent-nvim.sock")
        .envs(spec.env.iter().map(|(key, value)| (key, value)));
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");

    let report = fs::read_to_string(&report).unwrap_or_else(|e| panic!("{e}: {output:?}"));
    let lines: Vec<&str> = report.lines().collect();
    let devora = devora_home.path().display().to_string();
    let [config, data, state, cache, vendored_init_ran, host_loaded, host_variable, embedded, parent, swapfile] =
        lines[..]
    else {
        panic!("unexpected report: {report}");
    };
    for dir in [config, data, state, cache] {
        assert!(dir.starts_with(&devora), "{dir} isn't under {devora}");
    }
    assert_eq!(vendored_init_ran, "true");
    assert_eq!(host_loaded, "true");
    assert_eq!(
        host_variable, "",
        "the host plugin's path reaches the editor's children"
    );
    assert!(!marker.exists(), "the user's config ran");
    assert_eq!(embedded, "1");
    assert_eq!(parent, "", "the parent Neovim's address was inherited");
    assert_eq!(swapfile, "false");
}

/// Writes what the test checks to `report`, a line each.
fn report_command(report: &Path) -> String {
    format!(
        "lua vim.fn.writefile({{ vim.fn.stdpath('config'), vim.fn.stdpath('data'), vim.fn.stdpath('state'), \
         vim.fn.stdpath('cache'), \
         tostring(vim.iter(vim.fn.getscriptinfo()):any(function(s) return s.name:match('/Devora Sapphire%.app/Contents/Resources/neovim/init%.lua$') end)), \
         tostring(DevoraHost ~= nil), vim.env.DEVORA_NVIM_HOST or '', \
         tostring(vim.g.devora_embedded), vim.env.NVIM or '', \
         tostring(vim.o.swapfile) }}, {:?})",
        report.display().to_string()
    )
}

/// What the bundler does with the runtime directory: all of it, the vendored plugins included.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}
