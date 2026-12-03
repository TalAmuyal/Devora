//! Git commands that run without a user at a terminal: the repository update and task creation.

use std::path::Path;
use std::process::{Command, Stdio};

/// A `git` command in `dir` that fails at once, with git's own error, when a remote asks for a password, a host key confirmation or a key passphrase.
/// Creation runs git in a process group of its own, so a prompt on the terminal would stop it silently; the app has no terminal at all.
///
/// SSH gets `BatchMode=yes` unless the user chose their own SSH command (`core.sshCommand`, `GIT_SSH_COMMAND` or `GIT_SSH`).
/// That command is kept as it is, so one that prompts can still wait.
/// A credential helper that shows its own window (Git Credential Manager, for example) can still ask there.
pub(crate) fn command(dir: &Path) -> Command {
    command_with(dir, |name| std::env::var_os(name).is_some(), &[])
}

/// `config_env` is added to the `core.sshCommand` lookup only, so a test can keep the machine's own git config out of it.
fn command_with(
    dir: &Path,
    inherited: impl Fn(&str) -> bool,
    config_env: &[(&str, &Path)],
) -> Command {
    let mut command = Command::new("git");
    command.current_dir(dir).env("GIT_TERMINAL_PROMPT", "0");
    let user_chose_ssh_command = inherited("GIT_SSH_COMMAND")
        || inherited("GIT_SSH")
        || Command::new("git")
            .args(["config", "--get", "core.sshCommand"])
            .current_dir(dir)
            .envs(config_env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success());
    if !user_chose_ssh_command {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use devora_platform::child::{ChildRun, How, Stream, Timeout};
    use devora_platform::clock::ContinuousClock;
    use std::ffi::OsStr;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    /// A repository whose git sees no global or system config.
    struct Repo {
        dir: tempfile::TempDir,
        home: tempfile::TempDir,
    }

    impl Repo {
        fn new() -> Self {
            let repo = Repo {
                dir: tempfile::tempdir().unwrap(),
                home: tempfile::tempdir().unwrap(),
            };
            repo.git(&["init", "-q"]);
            repo
        }

        fn git(&self, args: &[&str]) {
            assert!(Command::new("git")
                .args(args)
                .current_dir(self.dir.path())
                .status()
                .unwrap()
                .success());
        }

        fn command(&self, inherited: impl Fn(&str) -> bool) -> Command {
            command_with(
                self.dir.path(),
                inherited,
                &[
                    ("HOME", self.home.path()),
                    ("GIT_CONFIG_NOSYSTEM", Path::new("1")),
                ],
            )
        }
    }

    fn env<'a>(command: &'a Command, name: &str) -> Option<&'a OsStr> {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
    }

    #[test]
    fn ssh_runs_in_batch_mode_when_the_user_chose_no_ssh_command() {
        let command = Repo::new().command(|_| false);
        assert_eq!(
            env(&command, "GIT_SSH_COMMAND"),
            Some(OsStr::new("ssh -o BatchMode=yes"))
        );
    }

    #[test]
    fn the_repositorys_ssh_command_is_kept() {
        let repo = Repo::new();
        repo.git(&["config", "core.sshCommand", "ssh -i key"]);
        let command = repo.command(|_| false);
        assert_eq!(env(&command, "GIT_SSH_COMMAND"), None);
    }

    #[test]
    fn an_inherited_ssh_command_is_kept() {
        let repo = Repo::new();
        for name in ["GIT_SSH_COMMAND", "GIT_SSH"] {
            let command = repo.command(|key| key == name);
            assert_eq!(env(&command, "GIT_SSH_COMMAND"), None, "{name}");
        }
    }

    /// An HTTP remote that answers every request with 401, so git needs credentials it doesn't have.
    fn remote_asking_for_credentials() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut connection in listener.incoming().flatten() {
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    match connection.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let _ = connection.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"devora\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        format!("http://{address}/repo.git")
    }

    #[test]
    fn a_fetch_that_needs_credentials_fails_at_once() {
        let repo = Repo::new();
        repo.git(&["remote", "add", "origin", &remote_asking_for_credentials()]);
        let mut command = repo.command(|_| false);
        command
            .args(["fetch", "origin", "main"])
            .env("HOME", repo.home.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_ASKPASS")
            .env_remove("SSH_ASKPASS");
        let ended = ChildRun::spawn(&mut command, Stream::Ignored, Stream::Collected)
            .unwrap()
            .wait(
                &AtomicBool::new(false),
                Some(Timeout {
                    after: Duration::from_secs(20),
                    clock: &ContinuousClock,
                }),
            )
            .unwrap();
        assert!(
            matches!(ended.how, How::Exited(status) if !status.success()),
            "{:?}: {}",
            ended.how,
            ended.stderr
        );
        assert!(
            ended.stderr.contains("terminal prompts disabled"),
            "{}",
            ended.stderr
        );
    }
}
