//! `debi gh` as an agent runs it: through the shim Devora ships, first on its PATH, with a fake real `gh` behind it and
//! a fake app answering on the IPC route. Nothing reaches GitHub.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

/// What the fake app was asked, as JSON, and how it answers: a token for the key `right`, none for `user`.
struct App {
    port: u16,
    asked: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl App {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
                log.lock().unwrap().push(request.clone());
                let (status, answer) = match (request["ask"].as_str(), request["key"].as_str()) {
                    (_, Some(key)) if key != "right" && key != "user" => (
                        403,
                        serde_json::json!({"error": "not a running agent's key"}),
                    ),
                    (Some("token"), Some("right")) => {
                        (200, serde_json::json!({"token": "ghs_from_the_app"}))
                    }
                    (Some("token"), _) => (200, serde_json::json!({"token": null})),
                    _ => (200, serde_json::json!({})),
                };
                let answer = answer.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .unwrap();
            }
        });
        Self { port, asked }
    }
}

/// An agent's layout: the shipped shim in `agent-shims/`, this `debi` in `bundled-apps/` beside it, and a fake real
/// `gh` in `real/`, which prints what it got and answers `pr comment` with a comment's URL.
struct Agent {
    root: tempfile::TempDir,
}

impl Agent {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let shims = root.path().join("agent-shims");
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("agent-shims/gh"),
            shims.join("gh"),
        )
        .unwrap();
        std::fs::create_dir_all(root.path().join("bundled-apps")).unwrap();
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_debi"),
            root.path().join("bundled-apps/debi"),
        )
        .unwrap();
        let real = root.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(
            real.join("gh"),
            "#!/bin/sh\n\
             echo \"args: $*\"\n\
             echo \"token: ${GH_TOKEN:-none}\"\n\
             if [ \"$1 $2\" = \"pr comment\" ]; then echo https://github.com/o/r/pull/7#issuecomment-123; fi\n\
             if [ \"$1\" = stdin ]; then echo \"stdin: $(cat)\"; fi\n\
             if [ -n \"$FAKE_401\" ]; then echo 'gh: Bad credentials (HTTP 401)' >&2; fi\n\
             exit ${FAKE_EXIT:-0}\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(real.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { root }
    }

    fn environment(&self, port: u16, key: &str) -> BTreeMap<String, String> {
        let shims = self.root.path().join("agent-shims");
        BTreeMap::from([
            (
                "PATH".into(),
                format!(
                    "{}:{}:/usr/bin:/bin",
                    shims.display(),
                    self.root.path().join("real").display()
                ),
            ),
            ("DEVORA_AGENT_SHIMS".into(), shims.display().to_string()),
            ("DEVORA_AGENT_KEY".into(), key.into()),
            ("DEVORA_IPC_PORT".into(), port.to_string()),
            ("HOME".into(), self.root.path().display().to_string()),
        ])
    }

    fn run(&self, environment: &BTreeMap<String, String>, line: &str, stdin: &str) -> Output {
        let mut child = Command::new("/bin/sh")
            .args(["-c", line])
            .current_dir(self.root.path())
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn an_agents_gh_is_the_real_one_as_its_identity_with_arguments_stdin_and_exit_code_passed_through()
{
    let app = App::start();
    let agent = Agent::new();
    let mut environment = agent.environment(app.port, "right");
    environment.insert("FAKE_EXIT".into(), "3".into());
    let ran = agent.run(&environment, "gh stdin -R o/r 'two words'", "piped in");
    assert_eq!(ran.status.code(), Some(3), "{}", text(&ran.stderr));
    assert_eq!(
        text(&ran.stdout),
        "args: stdin -R o/r two words\ntoken: ghs_from_the_app\nstdin: piped in\n"
    );
    assert_eq!(
        app.asked.lock().unwrap().as_slice(),
        [serde_json::json!({"ask": "token", "key": "right", "repo": "o/r"})]
    );

    let as_user = agent.run(
        &agent.environment(app.port, "user"),
        "gh pr view 7 -R o/r",
        "",
    );
    assert_eq!(
        text(&as_user.stdout),
        "args: pr view 7 -R o/r\ntoken: none\n"
    );

    let refused = agent.run(
        &agent.environment(app.port, "wrong"),
        "gh pr view 7 -R o/r",
        "",
    );
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(text(&refused.stdout), "", "the real gh doesn't run");
    assert!(
        text(&refused.stderr).contains("not a running agent's key"),
        "{}",
        text(&refused.stderr)
    );

    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let unreachable = agent.run(
        &agent.environment(closed, "right"),
        "gh pr view 7 -R o/r",
        "",
    );
    assert_eq!(unreachable.status.code(), Some(1));
    assert!(
        text(&unreachable.stderr).contains("can't reach Devora"),
        "{}",
        text(&unreachable.stderr)
    );
}

// With an identity, `gh` won't print its token, and a token GitHub refuses is reported so the next is minted afresh;
// as the user, `gh auth token` is the user's own business.
#[test]
fn an_identitys_token_is_never_printed_and_one_github_refuses_is_reported() {
    let app = App::start();
    let agent = Agent::new();
    let environment = agent.environment(app.port, "right");
    for line in ["gh auth token", "gh auth status --show-token"] {
        let refused = agent.run(&environment, line, "");
        assert_eq!(refused.status.code(), Some(1), "{line}");
        assert_eq!(text(&refused.stdout), "", "{line}: the real gh doesn't run");
        assert!(
            text(&refused.stderr).contains("so it is refused"),
            "{}",
            text(&refused.stderr)
        );
    }
    let as_user = agent.run(&agent.environment(app.port, "user"), "gh auth token", "");
    assert!(as_user.status.success());
    let mut refusing = environment.clone();
    refusing.insert("FAKE_401".into(), "1".into());
    refusing.insert("FAKE_EXIT".into(), "1".into());
    let ran = agent.run(&refusing, "gh pr comment 7 -R o/r --body Done.", "");
    assert_eq!(ran.status.code(), Some(1));
    assert!(
        text(&ran.stderr).contains("HTTP 401"),
        "gh's own stderr passes through"
    );
    let asked = app.asked.lock().unwrap();
    assert_eq!(
        asked.last().unwrap(),
        &serde_json::json!({"ask": "refused", "key": "right", "repo": "o/r"})
    );
}

#[test]
fn what_an_agent_posts_is_told_to_the_app_once_gh_confirmed_it() {
    let app = App::start();
    let agent = Agent::new();
    let environment = agent.environment(app.port, "right");
    let commented = agent.run(
        &environment,
        "gh pr comment https://github.com/o/r/pull/7 --body Done.",
        "",
    );
    assert!(commented.status.success(), "{}", text(&commented.stderr));
    assert!(text(&commented.stdout).ends_with("#issuecomment-123\n"));
    let reviewed = agent.run(
        &environment,
        "gh pr review 7 -R o/r --comment --body-file -",
        "Looks good.\r\n",
    );
    assert!(reviewed.status.success(), "{}", text(&reviewed.stderr));
    let mut failing = environment.clone();
    failing.insert("FAKE_EXIT".into(), "1".into());
    agent.run(&failing, "gh pr review 7 -R o/r --approve -b Never.", "");
    let asked = app.asked.lock().unwrap();
    let posted: Vec<_> = asked
        .iter()
        .filter(|asked| asked["ask"] == "posted")
        .collect();
    assert_eq!(
        posted,
        [
            &serde_json::json!({"ask": "posted", "key": "right", "repo": "o/r", "id": 123, "text": "Done."}),
            &serde_json::json!({"ask": "posted", "key": "right", "repo": "o/r", "id": null, "text": "Looks good.\r\n"}),
        ]
    );
}

// In the identity's launch environment, git reaches github.com over HTTPS whatever the remote says, so through the
// identity's credentials and not the user's SSH key; another host is left alone. The user's own rules that send
// github.com to SSH still win where they match (git applies one rewrite, and theirs comes first), as git answers here.
#[test]
fn git_goes_to_github_com_over_https_as_the_identity_unless_the_users_own_rule_says_ssh() {
    let agent = Agent::new();
    let user_config = agent.root.path().join("user.gitconfig");
    let mut users = agent.environment(0, "right");
    users.insert(
        "GIT_CONFIG_GLOBAL".into(),
        user_config.display().to_string(),
    );
    users.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    let mut identitys = users.clone();
    devora_agent_space::github_identity::git_as_identity(&mut identitys);
    let set_up = agent.run(
        &users,
        "git init -q repo && cd repo \
         && git remote add scp git@github.com:o/r.git \
         && git remote add ssh ssh://git@github.com/o/r.git \
         && git remote add https https://github.com/o/r.git \
         && git remote add other git@gitlab.com:o/r.git",
        "",
    );
    assert!(set_up.status.success(), "{}", text(&set_up.stderr));
    let urls = |environment: &BTreeMap<String, String>, user_rule: &str| -> Vec<String> {
        std::fs::write(&user_config, user_rule).unwrap();
        ["scp", "ssh", "https", "other"]
            .iter()
            .map(|remote| {
                let asked = agent.run(
                    environment,
                    &format!("cd repo && git remote get-url {remote} && git remote get-url --push {remote}"),
                    "",
                );
                assert!(asked.status.success(), "{}", text(&asked.stderr));
                format!("{remote}: {}", text(&asked.stdout).trim().replace('\n', " / push "))
            })
            .collect()
    };

    assert_eq!(
        urls(&identitys, ""),
        [
            "scp: https://github.com/o/r.git / push https://github.com/o/r.git",
            "ssh: https://github.com/o/r.git / push https://github.com/o/r.git",
            "https: https://github.com/o/r.git / push https://github.com/o/r.git",
            "other: git@gitlab.com:o/r.git / push git@gitlab.com:o/r.git",
        ]
    );
    assert_eq!(
        urls(&users, ""),
        [
            "scp: git@github.com:o/r.git / push git@github.com:o/r.git",
            "ssh: ssh://git@github.com/o/r.git / push ssh://git@github.com/o/r.git",
            "https: https://github.com/o/r.git / push https://github.com/o/r.git",
            "other: git@gitlab.com:o/r.git / push git@gitlab.com:o/r.git",
        ],
        "without the identity's entries, nothing is rewritten"
    );
    assert_eq!(
        urls(
            &identitys,
            "[url \"git@github.com:\"]\n\tinsteadOf = https://github.com/\n"
        )[2],
        "https: git@github.com:o/r.git / push git@github.com:o/r.git",
        "a user who sends github.com to SSH keeps it for an HTTPS remote"
    );
    assert_eq!(
        urls(
            &identitys,
            "[url \"git@github.com:\"]\n\tpushInsteadOf = https://github.com/\n"
        )[2],
        "https: https://github.com/o/r.git / push git@github.com:o/r.git",
        "and with pushInsteadOf, for its push"
    );
    assert_eq!(
        urls(
            &identitys,
            "[url \"ssh://git@github.com/\"]\n\tpushInsteadOf = git@github.com:\n"
        )[0],
        "scp: https://github.com/o/r.git / push ssh://git@github.com/o/r.git",
        "a pushInsteadOf for git@github.com: keeps an SSH remote's push on SSH"
    );
}

// git asks the agent's `gh` for github.com's credentials, as the identity's launch environment configures it, and
// gets the identity's token for the repository it names, without a config file.
#[test]
fn git_gets_the_identitys_token_for_the_repository_through_the_agents_gh() {
    let app = App::start();
    let agent = Agent::new();
    let mut environment = agent.environment(app.port, "right");
    devora_agent_space::github_identity::git_as_identity(&mut environment);
    environment.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    environment.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    let filled = agent.run(
        &environment,
        "git credential fill",
        "protocol=https\nhost=github.com\npath=o/r.git\n\n",
    );
    assert!(filled.status.success(), "{}", text(&filled.stderr));
    assert!(
        text(&filled.stdout).contains("username=x-access-token\npassword=ghs_from_the_app\n"),
        "{}",
        text(&filled.stdout)
    );
    assert_eq!(
        app.asked.lock().unwrap().as_slice(),
        [serde_json::json!({"ask": "token", "key": "right", "repo": "o/r"})]
    );
    // git erases the credentials GitHub refused, which marks the token stale.
    let rejected = agent.run(
        &environment,
        "git credential reject",
        "protocol=https\nhost=github.com\npath=o/r.git\nusername=x-access-token\npassword=ghs_from_the_app\n\n",
    );
    assert!(rejected.status.success(), "{}", text(&rejected.stderr));
    assert_eq!(
        app.asked.lock().unwrap().last().unwrap(),
        &serde_json::json!({"ask": "refused", "key": "right", "repo": "o/r"})
    );
}
