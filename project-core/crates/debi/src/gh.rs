//! `debi gh`: an agent's `gh` (its shim runs it, `crates/debi/agent-shims/gh`). It runs the real `gh`, the first one on
//! `PATH` past the shims, with the same arguments, stdin, stdout and exit code, and:
//! - as the agent's GitHub identity: the token it runs with comes from the app, over its IPC server, proven by the
//!   agent's key (`devora_agent_space::AGENT_KEY`), and reaches only the real `gh`'s environment. Without an identity
//!   the app answers none, and `gh` acts as the user. When the app can't be reached, it says so and fails rather than
//!   act as the user unasked.
//! - recording what it posted: a comment or a review on a pull request or an issue, once the real `gh` confirmed it
//!   (exit 0), is told to the app, by the ID `gh`'s answer gave where it gave one, else by its text, so that the
//!   agent's subscriptions leave it out (`devora_agent_space::github::Posted`).
//!   Only a post runs as a child, to read what it printed (and a 401 on it, which the app is told of so the next token
//!   is minted afresh); every other command is the real `gh` itself (`exec`).
//! - answering git's credential requests for github.com (`auth git-credential get`), which an agent with an identity
//!   is launched with (`devora_agent_space::github_identity::credential_helper`), with the identity's token for the
//!   repository git names; git's `erase`, after GitHub refused it, marks it stale.
//! - not printing the identity's token on its own commands (`auth token`, `auth status --show-token`). That keeps it
//!   out of a transcript by accident, not from the agent: it runs as the user, and could still obtain it.
//!
//! Outside an agent (no key), it is the real `gh`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const PORT: &str = "DEVORA_IPC_PORT";

pub fn run(args: &[OsString]) -> ExitCode {
    let Some(gh) = real_gh() else {
        eprintln!("debi gh: there is no `gh` on PATH (past Devora's own)");
        return ExitCode::from(crate::EXIT_CANNOT_RUN);
    };
    let app = App::from_environment();
    let Some(app) = app else {
        return exec(&gh, args, None);
    };
    let words: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if words.len() == 3 && words[0] == "auth" && words[1] == "git-credential" {
        return credential(&gh, args, &words[2], &app);
    }
    let repo = repository(&words);
    let token = match app.token(repo.as_deref().unwrap_or_default()) {
        Ok(token) => token,
        Err(error) => {
            eprintln!("debi gh: {error}");
            return ExitCode::FAILURE;
        }
    };
    if token.is_some() && shows_token(&words) {
        eprintln!(
            "debi gh: this would print the token of the GitHub identity your user set for you, so it is refused; \
             `gh` itself uses it for everything else"
        );
        return ExitCode::FAILURE;
    }
    // Only a post is run as a child, to read what it printed; everything else is the real `gh` itself.
    let Some(post) = Post::of(&words) else {
        return exec(&gh, args, token.as_deref());
    };
    let body = match &post {
        Post::Comment { body } | Post::Review { body } => body,
        Post::Api => &Body::None,
    };
    let fed = (*body == Body::Stdin).then(|| {
        let mut text = String::new();
        let _ = std::io::stdin().read_to_string(&mut text);
        text
    });
    let ran = match run_gh(&gh, args, token.as_deref(), fed.as_deref()) {
        Ok(ran) => ran,
        Err(error) => {
            eprintln!("debi gh: couldn't run {}: {error}", gh.display());
            return ExitCode::from(crate::EXIT_CANNOT_RUN);
        }
    };
    if ran.unauthorized && token.is_some() {
        // A token revoked or expired early: the next request gets a fresh one.
        let _ = app.refused(repo.as_deref().unwrap_or_default());
    }
    if ran.status.success() {
        record(&app, &post, body, fed.as_deref(), &ran.printed, repo);
    }
    crate::exit_code(ran.status)
}

/// Whether `words` ask `gh` to print its token.
fn shows_token(words: &[String]) -> bool {
    match (
        words.first().map(String::as_str),
        words.get(1).map(String::as_str),
    ) {
        (Some("auth"), Some("token")) => true,
        (Some("auth"), Some("status")) => words.iter().skip(2).any(|word| {
            word.starts_with("--show-token")
                || (word.starts_with('-') && !word.starts_with("--") && word.contains('t'))
        }),
        _ => false,
    }
}

/// What a run of the real `gh` printed, how it ended, and whether GitHub refused its credentials (401).
struct Ran {
    status: std::process::ExitStatus,
    printed: Vec<u8>,
    unauthorized: bool,
}

/// Runs the real `gh` as `token`, with `fed` as its stdin when given (else this one's), its stdout and stderr passed
/// through as they come and kept to read.
fn run_gh(
    gh: &Path,
    args: &[OsString],
    token: Option<&str>,
    fed: Option<&str>,
) -> std::io::Result<Ran> {
    let mut command = Command::new(gh);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if fed.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        });
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    let mut child = command.spawn()?;
    if let (Some(text), Some(mut stdin)) = (fed, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let stderr = child
        .stderr
        .take()
        .map(|stderr| std::thread::spawn(move || tee(stderr, std::io::stderr())));
    let printed = child
        .stdout
        .take()
        .map(|stdout| tee(stdout, std::io::stdout()))
        .unwrap_or_default();
    let said = stderr
        .and_then(|reading| reading.join().ok())
        .unwrap_or_default();
    let said = String::from_utf8_lossy(&said);
    Ok(Ran {
        status: child.wait()?,
        printed,
        unauthorized: said.contains("HTTP 401") || said.contains("Bad credentials"),
    })
}

/// Copies `from` to `to` as it comes, and returns what it copied.
fn tee(mut from: impl Read, mut to: impl Write) -> Vec<u8> {
    let mut copied = Vec::new();
    let mut buffer = [0; 8192];
    while let Ok(read) = from.read(&mut buffer) {
        if read == 0 {
            break;
        }
        let _ = to.write_all(&buffer[..read]);
        let _ = to.flush();
        copied.extend_from_slice(&buffer[..read]);
    }
    copied
}

/// The real `gh`: the first on `PATH` outside the agents' shims, those the launch named and this bundle's own (beside
/// its `bundled-apps`), so that the shim never finds itself.
fn real_gh() -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    let own =
        crate::own_dir().and_then(|dir| dir.parent().map(|bundle| bundle.join("agent-shims")));
    let named = std::env::var(devora_agent_space::SHIMS)
        .ok()
        .map(PathBuf::from);
    let path = match &own {
        Some(own) => path
            .split(':')
            .filter(|directory| {
                Path::new(directory).canonicalize().ok() != own.canonicalize().ok() || !own.exists()
            })
            .collect::<Vec<_>>()
            .join(":"),
        None => path,
    };
    match named {
        Some(shims) => devora_agent::program::resolve_past_shims("gh", &path, &shims),
        None => devora_agent::program::resolve("gh", Some(&path), None),
    }
}

fn exec(gh: &Path, args: &[OsString], token: Option<&str>) -> ExitCode {
    let mut command = Command::new(gh);
    command.args(args);
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    let error = command.exec();
    eprintln!("debi gh: couldn't run {}: {error}", gh.display());
    ExitCode::from(crate::EXIT_CANNOT_RUN)
}

/// The app, as the agent reaches it.
struct App {
    port: u16,
    key: String,
}

impl App {
    fn from_environment() -> Option<Self> {
        let key = std::env::var(devora_agent_space::AGENT_KEY).ok()?;
        let port = std::env::var(PORT).ok()?.parse().ok()?;
        Some(Self { port, key })
    }

    /// The token the agent's `gh` runs with for `repo`, or none when it acts as the user.
    fn token(&self, repo: &str) -> Result<Option<String>, String> {
        let answer =
            self.ask(serde_json::json!({"ask": "token", "key": self.key, "repo": repo}))?;
        Ok(answer["token"].as_str().map(str::to_owned))
    }

    /// Says GitHub refused the token the agent's `gh` ran with for `repo`, so that the next is minted afresh.
    fn refused(&self, repo: &str) -> Result<(), String> {
        self.ask(serde_json::json!({"ask": "refused", "key": self.key, "repo": repo}))
            .map(|_| ())
    }

    fn posted(&self, repo: &str, id: Option<u64>, text: Option<&str>) -> Result<(), String> {
        self.ask(serde_json::json!({"ask": "posted", "key": self.key, "repo": repo, "id": id, "text": text}))
            .map(|_| ())
    }

    fn ask(&self, request: serde_json::Value) -> Result<serde_json::Value, String> {
        let unreachable =
            |error: std::io::Error| format!("can't reach Devora (port {}): {error}", self.port);
        let mut stream =
            std::net::TcpStream::connect(("127.0.0.1", self.port)).map_err(unreachable)?;
        let body = request.to_string();
        write!(
            stream,
            "POST /agent/github HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .map_err(unreachable)?;
        let mut response = String::new();
        stream.read_to_string(&mut response).map_err(unreachable)?;
        let status: u16 = response
            .get(9..12)
            .and_then(|status| status.parse().ok())
            .unwrap_or(0);
        let answer: serde_json::Value = response
            .split_once("\r\n\r\n")
            .and_then(|(_, body)| serde_json::from_str(body).ok())
            .unwrap_or_default();
        if status != 200 {
            return Err(answer["error"].as_str().map_or_else(
                || format!("Devora answered {status}"),
                |error| format!("Devora: {error}"),
            ));
        }
        Ok(answer)
    }
}

/// Answers git's credential request (`get`) for github.com with the identity's token for the repository it names
/// (`useHttpPath`); anything else, or an agent with no identity, goes to the real `gh`.
fn credential(gh: &Path, args: &[OsString], operation: &str, app: &App) -> ExitCode {
    let mut asked = String::new();
    let _ = std::io::stdin().read_to_string(&mut asked);
    let fields: BTreeMap<&str, &str> = asked
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    let repo = fields
        .get("path")
        .map(|path| path.trim_end_matches(".git").trim_matches('/'))
        .unwrap_or_default();
    // git erases credentials GitHub refused: the next `get` gets a token minted afresh.
    if operation == "erase" && fields.get("host") == Some(&"github.com") {
        let _ = app.refused(repo);
    }
    if operation == "get" && fields.get("host") == Some(&"github.com") {
        match app.token(repo) {
            Ok(Some(token)) => {
                println!(
                    "protocol=https\nhost=github.com\nusername=x-access-token\npassword={token}"
                );
                return ExitCode::SUCCESS;
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("debi gh: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    let child = Command::new(gh).args(args).stdin(Stdio::piped()).spawn();
    let Ok(mut child) = child else {
        return ExitCode::from(crate::EXIT_CANNOT_RUN);
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(asked.as_bytes());
    }
    child.wait().map_or(ExitCode::FAILURE, crate::exit_code)
}

/// A command that posts a comment or a review, which `debi gh` records once `gh` confirmed it.
#[derive(Debug, PartialEq)]
enum Post {
    /// `pr comment`, `issue comment`: `gh` prints the comment's URL, which has its ID.
    Comment { body: Body },
    /// `pr review`: `gh` prints no ID, so its text is recorded.
    Review { body: Body },
    /// `api` POST to a comment or review endpoint: GitHub's answer has the ID.
    Api,
}

/// Where a post's text comes from.
#[derive(Debug, PartialEq)]
enum Body {
    Text(String),
    File(String),
    Stdin,
    None,
}

impl Post {
    fn of(words: &[String]) -> Option<Self> {
        let body = || {
            if let Some(text) = value(words, &["-b", "--body"]) {
                Body::Text(text)
            } else if let Some(file) = value(words, &["-F", "--body-file"]) {
                if file == "-" {
                    Body::Stdin
                } else {
                    Body::File(file)
                }
            } else {
                Body::None
            }
        };
        match (words.first()?.as_str(), words.get(1).map(String::as_str)) {
            ("pr" | "issue", Some("comment"))
                if !words.iter().any(|word| word.starts_with("--edit")) =>
            {
                Some(Post::Comment { body: body() })
            }
            ("pr", Some("review")) => Some(Post::Review { body: body() }),
            ("api", _) => {
                let path = api_path(words)?;
                let method = value(words, &["-X", "--method"]).map(|method| method.to_uppercase());
                let fields = words.iter().any(|word| {
                    ["-f", "-F", "--field", "--raw-field", "--input"].contains(&word.as_str())
                        || word.starts_with("--field=")
                        || word.starts_with("--raw-field=")
                        || word.starts_with("--input=")
                });
                let posts = method.as_deref() == Some("POST") || (method.is_none() && fields);
                let endpoint = path.split('/').collect::<Vec<_>>();
                let comments = matches!(
                    endpoint.as_slice(),
                    ["repos", _, _, "issues", _, "comments"]
                        | ["repos", _, _, "pulls", _, "comments"]
                        | ["repos", _, _, "pulls", _, "reviews"]
                        | ["repos", _, _, "pulls", _, "comments", _, "replies"]
                );
                (posts && comments).then_some(Post::Api)
            }
            _ => None,
        }
    }
}

/// The value of the first of `flags` in `words` (`-b text`, `--body text` or `--body=text`).
fn value(words: &[String], flags: &[&str]) -> Option<String> {
    words.iter().enumerate().find_map(|(at, word)| {
        flags.iter().find_map(|flag| {
            if word == flag {
                words.get(at + 1).cloned()
            } else {
                word.strip_prefix(&format!("{flag}=")).map(str::to_owned)
            }
        })
    })
}

/// `gh api`'s endpoint: its first word that isn't a flag or a flag's value, without a leading `/` or a query.
fn api_path(words: &[String]) -> Option<String> {
    let path = positional(&words[1..]).next()?.trim_start_matches('/');
    Some(path.split('?').next().unwrap_or(path).to_owned())
}

/// The repository (`owner/name`) a `gh` command acts on: its `--repo`, a github.com URL among its positional
/// arguments (never a flag's value, such as a comment's text that links another repository), an `api` path's, or
/// else the current directory's `origin`, as `gh` itself would pick.
fn repository(words: &[String]) -> Option<String> {
    if let Some(repo) = value(words, &["-R", "--repo"]) {
        return Some(repo.trim_start_matches("https://github.com/").to_owned());
    }
    // A URL is where `gh` takes one, the first argument after `pr` or `issue` and its subcommand; never a flag's
    // value, such as a comment's text that links another repository.
    if matches!(words.first().map(String::as_str), Some("pr" | "issue")) {
        if let Some(repo) = words.get(2).and_then(|word| from_url(word)) {
            return Some(repo);
        }
    }
    if words.first().map(String::as_str) == Some("api") {
        if let Some(path) = api_path(words) {
            if let ["repos", owner, name, ..] = path.split('/').collect::<Vec<_>>().as_slice() {
                if !owner.starts_with('{') && !name.starts_with('{') {
                    return Some(format!("{owner}/{name}"));
                }
            }
        }
    }
    origin()
}

/// The flags of `gh`'s commands that take a value, which a positional argument isn't.
const TAKING_VALUE: &[&str] = &[
    "-b",
    "--body",
    "-F",
    "--body-file",
    "-t",
    "--title",
    "-R",
    "--repo",
    "-f",
    "--field",
    "--raw-field",
    "-H",
    "--header",
    "-X",
    "--method",
    "-q",
    "--jq",
    "--template",
    "--input",
    "-m",
    "--milestone",
    "-a",
    "--assignee",
    "-l",
    "--label",
    "-B",
    "--base",
    "--head",
    "-p",
    "--project",
    "-r",
    "--reviewer",
    "--hostname",
    "--cache",
    "--preview",
];

/// `words` that are neither flags nor a flag's value.
fn positional(words: &[String]) -> impl Iterator<Item = &String> {
    let mut taking = false;
    words.iter().filter(move |word| {
        if std::mem::take(&mut taking) {
            return false;
        }
        if word.starts_with('-') {
            taking = TAKING_VALUE.contains(&word.as_str());
            return false;
        }
        true
    })
}

/// `owner/name` of a github.com URL, in its HTTPS or SSH form.
fn from_url(text: &str) -> Option<String> {
    let rest = text
        .strip_prefix("https://github.com/")
        .or_else(|| text.strip_prefix("git@github.com:"))
        .or_else(|| text.strip_prefix("ssh://git@github.com/"))?;
    let mut parts = rest.split(['/', '#', '?']);
    let owner = parts.next().filter(|owner| !owner.is_empty())?;
    let name = parts.next().filter(|name| !name.is_empty())?;
    Some(format!("{owner}/{}", name.trim_end_matches(".git")))
}

fn origin() -> Option<String> {
    let output = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    from_url(String::from_utf8_lossy(&output.stdout).trim())
}

/// Tells the app what `gh` confirmed it posted: by the ID its answer gave, else by the post's text.
fn record(
    app: &App,
    post: &Post,
    body: &Body,
    fed: Option<&str>,
    printed: &[u8],
    repo: Option<String>,
) {
    let printed = String::from_utf8_lossy(printed);
    let (repo, id, text) = match post {
        Post::Comment { .. } => {
            // `gh` ends with the comment's URL.
            let url = printed
                .lines()
                .rev()
                .find(|line| line.contains("github.com/"));
            (
                url.and_then(from_url).or(repo),
                url.and_then(comment_id),
                text_of(body, fed),
            )
        }
        Post::Review { .. } => (repo, None, text_of(body, fed)),
        Post::Api => (repo, answer_id(&printed), None),
    };
    if let Some(repo) = repo.filter(|_| id.is_some() || text.is_some()) {
        if let Err(error) = app.posted(&repo, id, text.as_deref()) {
            eprintln!(
                "debi gh: couldn't tell Devora what was posted, so it may report it back: {error}"
            );
        }
    }
}

fn text_of(body: &Body, fed: Option<&str>) -> Option<String> {
    match body {
        Body::Text(text) => Some(text.clone()),
        Body::File(file) => std::fs::read_to_string(file).ok(),
        Body::Stdin => fed.map(str::to_owned),
        Body::None => None,
    }
}

/// The comment's ID in its URL (`…#issuecomment-123`, `…#discussion_r123`).
fn comment_id(url: &str) -> Option<u64> {
    let fragment = url.trim().rsplit_once('#')?.1;
    fragment
        .strip_prefix("issuecomment-")
        .or_else(|| fragment.strip_prefix("discussion_r"))
        .or_else(|| fragment.strip_prefix("pullrequestreview-"))?
        .parse()
        .ok()
}

/// The `id` of GitHub's answer, as `gh api` printed it (after its headers, with `-i`).
fn answer_id(printed: &str) -> Option<u64> {
    let body = match printed.find("\r\n\r\n").or_else(|| printed.find("\n\n")) {
        Some(at) if printed.starts_with("HTTP/") => &printed[at..],
        _ => printed,
    };
    serde_json::from_str::<serde_json::Value>(body.trim()).ok()?["id"].as_u64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn posts_are_told_from_other_commands_with_where_their_text_comes_from() {
        assert_eq!(
            Post::of(&words("pr comment 7 --body Done.")),
            Some(Post::Comment {
                body: Body::Text("Done.".into())
            })
        );
        assert_eq!(
            Post::of(&words("issue comment 7 -F -")),
            Some(Post::Comment { body: Body::Stdin })
        );
        assert_eq!(
            Post::of(&words("pr review 7 --approve --body=LGTM")),
            Some(Post::Review {
                body: Body::Text("LGTM".into())
            })
        );
        assert_eq!(Post::of(&words("pr comment 7 --edit-last -b x")), None);
        assert_eq!(
            Post::of(&words("api repos/o/r/issues/7/comments -f body=Hi")),
            Some(Post::Api)
        );
        assert_eq!(
            Post::of(&words(
                "api -X POST /repos/o/r/pulls/7/reviews --input review.json"
            )),
            Some(Post::Api)
        );
        assert_eq!(
            Post::of(&words("api repos/o/r/issues/7/comments")),
            None,
            "a GET"
        );
        assert_eq!(
            Post::of(&words("api -X PATCH repos/o/r/issues/comments/9 -f body=x")),
            None
        );
        assert_eq!(Post::of(&words("pr view 7")), None);
    }

    #[test]
    fn the_repository_is_the_commands_own_or_its_urls_or_its_api_paths() {
        assert_eq!(
            repository(&words("pr view 7 -R o/r")).as_deref(),
            Some("o/r")
        );
        assert_eq!(
            repository(&words("pr comment https://github.com/o/r/pull/7 -b x")).as_deref(),
            Some("o/r")
        );
        assert_eq!(
            repository(&words("api /repos/o/r/pulls/7")).as_deref(),
            Some("o/r")
        );
        assert_eq!(
            repository(&words(
                "pr comment https://github.com/o/r/pull/7 --body https://github.com/x/y/pull/1"
            ))
            .as_deref(),
            Some("o/r"),
            "a link in the comment's text isn't where it goes"
        );
        for line in [
            "pr close 5 -c https://github.com/x/y/pull/1",
            "issue close 5 --comment https://github.com/x/y/issues/1",
            "pr merge 5 --subject https://github.com/x/y",
        ] {
            assert_ne!(repository(&words(line)).as_deref(), Some("x/y"), "{line}");
        }
        assert_eq!(
            repository(&words(
                "pr close https://github.com/o/r/pull/5 -c https://github.com/x/y"
            ))
            .as_deref(),
            Some("o/r")
        );
        assert_eq!(
            positional(&words(
                "api -X POST -f body=https://github.com/x/y repos/o/r/issues/7/comments"
            ))
            .collect::<Vec<_>>(),
            ["api", "repos/o/r/issues/7/comments"]
        );
        assert_eq!(from_url("git@github.com:o/r.git").as_deref(), Some("o/r"));
    }

    #[test]
    fn only_the_commands_that_print_the_token_are_refused() {
        assert!(shows_token(&words("auth token")));
        assert!(shows_token(&words("auth status --show-token")));
        assert!(shows_token(&words("auth status -t")));
        assert!(shows_token(&words("auth status -at")));
        assert!(shows_token(&words("auth status --show-token=1")));
        assert!(!shows_token(&words("auth status")));
        assert!(!shows_token(&words("auth git-credential get")));
        assert!(!shows_token(&words("pr view 7")));
    }

    #[test]
    fn ids_come_from_a_comments_url_or_an_answers_body() {
        assert_eq!(
            comment_id("https://github.com/o/r/pull/7#issuecomment-123\n"),
            Some(123)
        );
        assert_eq!(
            comment_id("https://github.com/o/r/pull/7#discussion_r45"),
            Some(45)
        );
        assert_eq!(comment_id("https://github.com/o/r/pull/7"), None);
        assert_eq!(answer_id(r#"{"id": 9, "body": "x"}"#), Some(9));
        assert_eq!(
            answer_id("HTTP/2.0 201 Created\r\nEtag: x\r\n\r\n{\"id\": 10}"),
            Some(10)
        );
    }
}
