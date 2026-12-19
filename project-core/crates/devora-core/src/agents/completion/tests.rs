use super::*;
use serde_json::json;
use std::process::Command;

fn log(dir: &Path) -> Arc<Log> {
    Arc::new(Log::open(&dir.join("log")).unwrap())
}

/// An initialize-only lookup by the fake CLI in `space`, which lists `space`'s project commands.
fn lookup(space: &Path, report: &Path) -> SessionOptions {
    let agent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../devora-agent/tests");
    SessionOptions {
        program: agent.join("support/fake_cli.py"),
        working_directory: space.to_path_buf(),
        instructions: devora_agent::session::Instructions::Append(String::new()),
        model: String::new(),
        effort: None,
        permission_mode: "default".into(),
        plugins: vec![],
        settings: json!({}),
        environment: BTreeMap::from([
            ("PATH".into(), std::env::var("PATH").unwrap()),
            (
                "DEVORA_FAKE_FIXTURES".into(),
                agent.join("fixtures/claude-2.1.312").display().to_string(),
            ),
            ("DEVORA_FAKE_REPORT".into(), report.display().to_string()),
        ]),
        resume: None,
        tools: vec![],
        tool_groups: BTreeSet::new(),
    }
}

fn command(space: &Path, name: &str) {
    std::fs::create_dir_all(space.join(".claude/commands")).unwrap();
    std::fs::write(
        space.join(format!(".claude/commands/{name}.md")),
        "Does it.\n",
    )
    .unwrap();
}

fn listed(report: &Path) -> usize {
    std::fs::read_to_string(report)
        .unwrap_or_default()
        .matches("commands-listed")
        .count()
}

fn words(completions: Vec<Completion>) -> Vec<String> {
    completions
        .into_iter()
        .map(|completion| completion.word)
        .collect()
}

#[tokio::test]
async fn the_commands_are_the_spaces_own_and_not_claude_codes() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    command(&one, "deploy");
    command(&one, "review");
    command(&two, "triage");
    let completions = Arc::new(Completions::new(log(dir.path())));
    let report = dir.path().join("report.jsonl");

    let all = completions
        .commands(&one, || Ok(lookup(&one, &report)), "")
        .await
        .unwrap();
    assert_eq!(
        words(all.clone()),
        ["deploy", "review"],
        "Claude Code's own `clear` is left out"
    );
    assert_eq!(all[0].description, "deploy (project)");
    assert_eq!(
        words(
            completions
                .commands(&one, || Ok(lookup(&one, &report)), "RE")
                .await
                .unwrap()
        ),
        ["review"],
        "a prefix of the name, in any case"
    );
    assert_eq!(
        words(
            completions
                .commands(&two, || Ok(lookup(&two, &report)), "")
                .await
                .unwrap()
        ),
        ["triage"],
        "another space has its own"
    );
    assert_eq!(listed(&report), 2, "one lookup per space, then from memory");
}

#[tokio::test]
async fn an_old_list_is_served_while_a_new_one_is_looked_up() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path().join("space");
    command(&space, "deploy");
    let mut completions = Completions::new(log(dir.path()));
    completions.commands_fresh = Duration::ZERO;
    let completions = Arc::new(completions);
    let report = dir.path().join("report.jsonl");
    assert_eq!(
        words(
            completions
                .commands(&space, || Ok(lookup(&space, &report)), "")
                .await
                .unwrap()
        ),
        ["deploy"]
    );

    command(&space, "added");
    assert_eq!(
        words(
            completions
                .commands(&space, || Ok(lookup(&space, &report)), "")
                .await
                .unwrap()
        ),
        ["deploy"],
        "the old list, at once"
    );
    let mut refreshed = Vec::new();
    for _ in 0..500 {
        refreshed = words(
            completions
                .commands(&space, || Ok(lookup(&space, &report)), "")
                .await
                .unwrap(),
        );
        if refreshed.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        refreshed,
        ["added", "deploy"],
        "the new command, without a restart"
    );
}

#[test]
fn a_path_matches_by_its_start_then_by_a_components() {
    let paths: Vec<String> = [
        "Devora/",
        "Devora/docs/",
        "Devora/docs/host.md",
        "Devora/project-core/",
        "Devora/project-core/host.lua",
        "Devora/README.md",
        "memory/",
        "memory/README.md",
        "notes.txt",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        matching(&paths, "dev"),
        [
            "Devora/",
            "Devora/README.md",
            "Devora/docs/",
            "Devora/project-core/",
            "Devora/docs/host.md",
            "Devora/project-core/host.lua"
        ],
        "the nearest first, in any case"
    );
    assert_eq!(
        matching(&paths, "Devora/d"),
        ["Devora/docs/", "Devora/docs/host.md"]
    );
    assert_eq!(
        matching(&paths, "host"),
        ["Devora/docs/host.md", "Devora/project-core/host.lua"],
        "a component's start finds a path deep in the tree"
    );
    assert_eq!(
        matching(&paths, "readme"),
        ["Devora/README.md", "memory/README.md"]
    );
    assert_eq!(matching(&paths, "zzz"), Vec::<String>::new());
    let many: Vec<String> = (0..200).map(|n| format!("file{n:03}")).collect();
    assert_eq!(matching(&many, "").len(), MOST_ITEMS);
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success(), "git {arguments:?}");
}

#[tokio::test]
async fn a_spaces_paths_are_its_worktrees_as_git_lists_them_and_its_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path();
    let repo = space.join("Repo");
    std::fs::create_dir_all(repo.join("src/deep")).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(repo.join("src/deep/main.rs"), "").unwrap();
    git(&repo, &["add", "."]);
    std::fs::write(repo.join("untracked.txt"), "").unwrap();
    std::fs::create_dir_all(repo.join("build")).unwrap();
    std::fs::write(repo.join("build/out.bin"), "").unwrap();
    std::fs::create_dir_all(space.join("memory")).unwrap();
    std::fs::write(space.join("memory/README.md"), "").unwrap();
    std::fs::create_dir_all(space.join(".hidden")).unwrap();
    std::fs::write(space.join(".hidden/secret"), "").unwrap();
    std::fs::write(space.join("agent.json"), "").unwrap();
    std::fs::write(repo.join("שלום.md"), "").unwrap();
    // A worktree whose repository has gone: git can't list it, and it is walked instead.
    let stale = space.join("Stale");
    std::fs::create_dir_all(stale.join("lib")).unwrap();
    std::fs::write(stale.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    std::fs::write(stale.join("lib/kept.rs"), "").unwrap();

    let completions = Arc::new(Completions::new(log(&std::env::temp_dir())));
    let all = words(completions.paths(space, "").await.unwrap());
    let mut sorted = all.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            "Repo/",
            "Repo/.gitignore",
            "Repo/src/",
            "Repo/src/deep/",
            "Repo/src/deep/main.rs",
            "Repo/untracked.txt",
            "Repo/שלום.md",
            "Stale/",
            "Stale/lib/",
            "Stale/lib/kept.rs",
            "agent.json",
            "memory/",
            "memory/README.md",
        ],
        "what git ignores and what is hidden outside git are left out; a non-ASCII name is as typed; a worktree git \
         can't list is still offered"
    );
    assert_eq!(
        words(completions.paths(space, "Repo/src/").await.unwrap()),
        ["Repo/src/deep/", "Repo/src/deep/main.rs"]
    );
}

/// Quick Open's listing with what's ignored: what git ignores and hidden entries are in it, `.git` never, and it is
/// cached apart from the `@` completion's, which still leaves them out.
#[tokio::test]
async fn a_listing_with_what_is_ignored_has_it_and_hidden_entries_but_never_git_itself() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path();
    let repo = space.join("Repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "build/\n.env\n").unwrap();
    std::fs::write(repo.join("main.rs"), "").unwrap();
    git(&repo, &["add", "."]);
    std::fs::create_dir_all(repo.join("build")).unwrap();
    std::fs::write(repo.join("build/out.bin"), "").unwrap();
    std::fs::write(repo.join(".env"), "").unwrap();
    std::fs::create_dir_all(space.join(".hidden")).unwrap();
    std::fs::write(space.join(".hidden/secret"), "").unwrap();
    std::fs::create_dir_all(space.join("notes")).unwrap();
    std::fs::write(space.join("notes/.draft"), "").unwrap();

    let completions = Arc::new(Completions::new(log(&std::env::temp_dir())));
    let with_ignored = completions.listed(space, true).await.unwrap();
    for path in [
        "Repo/build/out.bin",
        "Repo/.env",
        ".hidden/secret",
        "notes/.draft",
    ] {
        assert!(
            with_ignored.paths.contains(&path.to_owned()),
            "{path} in {with_ignored:?}"
        );
    }
    assert!(
        !with_ignored.paths.iter().any(|path| path.contains(".git/")),
        "nothing of a .git: {with_ignored:?}"
    );
    let without = completions.listed(space, false).await.unwrap();
    for path in [
        "Repo/build/out.bin",
        "Repo/.env",
        ".hidden/secret",
        "notes/.draft",
    ] {
        assert!(
            !without.paths.contains(&path.to_owned()),
            "{path} left out of {without:?}"
        );
    }
}

/// With what's ignored, a big ignored folder in one worktree can't push out another worktree's tracked files: the
/// listing without what's ignored comes first, the ignored entries fill the rest up to the cap, and the listing says it
/// was cut.
#[tokio::test]
async fn ignored_files_fill_the_cap_only_after_what_the_listing_without_them_has() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path();
    for repo in ["A", "B"] {
        let repo = space.join(repo);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(repo.join("main.rs"), "").unwrap();
        git(&repo, &["add", "."]);
    }
    std::fs::create_dir_all(space.join("A/target")).unwrap();
    for n in 0..50 {
        std::fs::write(space.join(format!("A/target/{n}.o")), "").unwrap();
    }
    let mut completions = Completions::new(log(&std::env::temp_dir()));
    completions.most_paths = 20;
    let completions = Arc::new(completions);

    let without = completions.listed(space, false).await.unwrap();
    assert!(!without.cut, "{without:?}");
    let with_ignored = completions.listed(space, true).await.unwrap();
    assert!(with_ignored.cut, "50 ignored files can't all fit in 20");
    assert_eq!(with_ignored.paths.len(), 20);
    for path in &without.paths {
        assert!(
            with_ignored.paths.contains(path),
            "{path} is kept: {with_ignored:?}"
        );
    }
    assert!(with_ignored
        .paths
        .iter()
        .any(|path| path.starts_with("A/target/")));
}

/// A worktree of tens of thousands of files: its first answer, which lists it, comes within the listing's bound, and
/// the keys typed while it runs, and after, share that one listing.
#[tokio::test]
async fn a_large_worktree_answers_within_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("Big");
    for group in 0..100 {
        let directory = repo.join(format!("group{group:03}"));
        std::fs::create_dir_all(&directory).unwrap();
        for file in 0..300 {
            std::fs::write(directory.join(format!("file{file:03}.txt")), "").unwrap();
        }
    }
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);

    let completions = Arc::new(Completions::new(log(dir.path())));
    let started = Instant::now();
    // The keys typed while the first listing runs share it.
    let asks: Vec<_> = ["Big/group050/file1", "f", "fi", "fil", "file2"]
        .into_iter()
        .map(|typed| {
            let completions = completions.clone();
            let space = dir.path().to_path_buf();
            tokio::spawn(async move { completions.paths(&space, typed).await.unwrap() })
        })
        .collect();
    let mut answers = Vec::new();
    for ask in asks {
        answers.push(ask.await.unwrap());
    }
    assert!(
        started.elapsed() < LISTING_TIMEOUT,
        "listed in {:?}",
        started.elapsed()
    );
    assert_eq!(answers[0].len(), MOST_ITEMS);
    assert_eq!(
        completions.listings_started.load(Ordering::Relaxed),
        1,
        "one listing for every key"
    );
    for typed in ["file29", "group0"] {
        completions.paths(dir.path(), typed).await.unwrap();
    }
    assert_eq!(
        completions.listings_started.load(Ordering::Relaxed),
        1,
        "then from memory"
    );
}
