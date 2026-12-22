//! Comment threads as the connector returns them, and who a comment is for: the agents it mentions or that follow its
//! thread, and the user.
//!
//! Every name and text the connector returns is wrapped in a tag of its own (`<untrusted-comment-…>`), which is taken
//! off here: what Devora passes on is still other people's words, framed as information.

use serde_json::Value;

/// One comment, its texts unwrapped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    /// The connector's opaque id of the account it was written for; None when the answer has none, which matches
    /// nothing. A reply the user's own Claude posted carries the user's id (seen live); another person's Claude reply
    /// is expected to carry that person's (not seen).
    pub author_id: Option<String>,
    pub author: String,
    /// The author's access to the artifact: owner, editor or commenter.
    pub access: String,
    pub text: String,
    pub created_at: String,
    /// Written by the user, and not a reply Claude posted for them (an agent's reply is posted under the user's name).
    pub by_user: bool,
    /// A reply the user's own Claude posted for them: an agent's reply, among others. The connector doesn't mark it
    /// `by_user` (seen live), so it is told by its author id being the user's, as the user's own comments in the
    /// thread show it; another person's Claude reply carries theirs, and is someone else's comment.
    pub by_claude: bool,
    /// A reply any Claude posted, the user's or another person's: only for telling whether a reply was already posted,
    /// where a reply the connector marks differently than expected must still count, so it is never posted twice.
    pub claude_reply: bool,
}

/// A thread as the list of threads shows it: its first comment, and how far it has gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    pub id: String,
    pub comment_count: u64,
    pub last_comment_at: String,
    /// Whether the user sent it to Claude by hand, which opens it to a plain reply.
    pub sent_by_user: bool,
    pub first: Comment,
}

/// The threads of `read_all_comments` without a thread.
pub fn parse_threads(json: &str) -> Result<Vec<ThreadSummary>, String> {
    let answer = crate::json_answer(json)?;
    let threads = answer["threads"]
        .as_array()
        .ok_or("the answer has no threads")?;
    threads
        .iter()
        .map(|thread| {
            Ok(ThreadSummary {
                id: field(thread, "id")?,
                comment_count: thread["comment_count"]
                    .as_u64()
                    .ok_or("a thread has no comment_count")?,
                last_comment_at: field(thread, "last_comment_at")?,
                sent_by_user: thread["sent_by_user"] == true,
                first: comment(&thread["first_comment"])?,
            })
        })
        .collect()
}

/// The comments of one thread, oldest first, from `read_all_comments` with that thread.
pub fn parse_thread(json: &str) -> Result<Vec<Comment>, String> {
    let answer = crate::json_answer(json)?;
    let mut comments = answer["thread"]["comments"]
        .as_array()
        .ok_or("the answer has no comments")?
        .iter()
        .map(comment)
        .collect::<Result<Vec<_>, _>>()?;
    mark_users_claude(&mut comments);
    Ok(comments)
}

/// Marks the Claude replies posted for the user: those whose author id is that of one of the user's own comments.
fn mark_users_claude(comments: &mut [Comment]) {
    let users: std::collections::BTreeSet<String> = comments
        .iter()
        .filter(|comment| comment.by_user)
        .filter_map(|comment| comment.author_id.clone())
        .collect();
    for comment in comments {
        comment.by_claude = comment.claude_reply
            && comment
                .author_id
                .as_ref()
                .is_some_and(|id| users.contains(id));
    }
}

fn comment(value: &Value) -> Result<Comment, String> {
    Ok(Comment {
        id: field(value, "id")?,
        author_id: value["author_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        author: unwrapped(&field(value, "author_name")?),
        access: field(value, "author_access")?,
        text: unwrapped(&field(value, "text")?),
        created_at: field(value, "created_at")?,
        by_user: value["by_user"] == true && value["author_role"] != "assistant",
        // Known only beside the user's own comments (`mark_users_claude`).
        by_claude: false,
        claude_reply: value["author_role"] == "assistant",
    })
}

fn field(value: &Value, name: &str) -> Result<String, String> {
    value[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("a {name} is missing"))
}

/// `text` without the connector's tag around it.
fn unwrapped(text: &str) -> String {
    const OPEN: &str = "<untrusted-comment-";
    let Some(rest) = text.strip_prefix(OPEN) else {
        return text.to_owned();
    };
    let Some((name, inner)) = rest.split_once('>') else {
        return text.to_owned();
    };
    inner
        .strip_suffix(&format!("</untrusted-comment-{name}>"))
        .unwrap_or(text)
        .to_owned()
}

/// Whether `text` mentions `name` as `@name`: in any case, and as a whole word (`@Delta,` but not `@Deltas` or
/// `a@delta.dev`).
pub fn mentions(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let lower = text.to_lowercase();
    let name = name.to_lowercase();
    let needle = format!("@{name}");
    lower.match_indices(&needle).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + needle.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// Whether `text` mentions the user: `@me`, or the first word of the name the user's comments carry.
pub fn mentions_user(text: &str, user_name: Option<&str>) -> bool {
    mentions(text, "me")
        || user_name
            .and_then(|name| name.split_whitespace().next())
            .is_some_and(|first| mentions(text, first))
}

/// The mark an agent's reply starts with (`Delta: …`), by which its own replies are told from the others'.
pub fn reply_mark(agent: &str) -> String {
    format!("{agent}: ")
}

/// The agent whose reply `comment` is, by its mark: only a reply Claude posted can be one, so nobody else's comment
/// passes for an agent's.
pub fn replying_agent<'a>(comment: &Comment, agents: &'a [String]) -> Option<&'a String> {
    if !comment.by_claude {
        return None;
    }
    agents
        .iter()
        .find(|agent| comment.text.starts_with(&reply_mark(agent)))
}

/// Whether `agent`, one of the profile's `agents`, may reply in a thread (its comments, oldest first), by the user's
/// rule: the user started it, one of the user's own comments in it mentions one of the agents, and `agent` is
/// mentioned in it by the user or in an agent's reply. A mention by anyone else opens nothing. The connector also
/// refuses a thread the user didn't start; Devora's rule holds whatever it does.
pub fn may_reply(thread: &[Comment], agent: &str, agents: &[String]) -> bool {
    let by_user_or_agent =
        |comment: &Comment| comment.by_user || replying_agent(comment, agents).is_some();
    thread.first().is_some_and(|first| first.by_user)
        && thread.iter().any(|comment| {
            comment.by_user && agents.iter().any(|known| mentions(&comment.text, known))
        })
        && thread
            .iter()
            .any(|comment| by_user_or_agent(comment) && mentions(&comment.text, agent))
}

/// `text` as `agent`'s reply: starting with its mark, which isn't added again when the agent wrote it already.
pub fn marked_reply(agent: &str, text: &str) -> String {
    let text = text.trim();
    let written = text
        .get(..agent.len() + 1)
        .is_some_and(|start| start.eq_ignore_ascii_case(&format!("{agent}:")));
    let body = if written {
        text[agent.len() + 1..].trim_start()
    } else {
        text
    };
    format!("{}{body}", reply_mark(agent))
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREADS: &str = r#"{"notice":"…","threads":[{"id":"t1","created_at":"2026-12-20T09:40:38Z","sent_by_user":false,
        "comment_count":2,"last_comment_at":"2026-12-20T09:41:00Z","first_comment":{"id":"c1","author_id":"u_1",
        "author_name":"<untrusted-comment-ab12>Tal Amuyal</untrusted-comment-ab12>","author_access":"owner",
        "text":"<untrusted-comment-ab12>@Delta, can you read this?</untrusted-comment-ab12>",
        "created_at":"2026-12-20T09:40:38Z","by_user":true}}]}"#;

    #[test]
    fn a_thread_list_parses_with_the_tags_taken_off() {
        let threads = parse_threads(THREADS).unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].comment_count, 2);
        assert_eq!(threads[0].first.author, "Tal Amuyal");
        assert_eq!(threads[0].first.text, "@Delta, can you read this?");
        assert!(threads[0].first.by_user);
    }

    #[test]
    fn a_reply_claude_posted_for_the_user_is_not_the_users_comment() {
        let thread = parse_thread(
            r#"{"thread":{"id":"t1","comments":[
            {"id":"c1","author_id":"u_tal","author_name":"Tal","author_access":"owner","text":"@Delta go","created_at":"x",
             "by_user":true},
            {"id":"c2","author_id":"u_tal","author_name":"Tal","author_access":"owner","text":"Delta: @Bravo, check this",
             "created_at":"y","author_role":"assistant"}]}}"#,
        )
        .unwrap();
        assert!(thread[0].by_user);
        assert!(
            !thread[1].by_user && thread[1].by_claude,
            "the user's Claude reply, as the connector shows it"
        );
        let agents = ["Bravo".to_owned(), "Delta".to_owned()];
        assert_eq!(replying_agent(&thread[1], &agents), Some(&agents[1]));
        assert_eq!(replying_agent(&thread[0], &agents), None);
        assert!(may_reply(&thread, "Delta", &agents));
        assert!(
            may_reply(&thread, "Bravo", &agents),
            "an agent's mention opens the thread to the agent it mentions, once the user mentioned one"
        );
    }

    #[test]
    fn only_the_users_mention_of_an_agent_opens_a_thread_and_only_to_the_agents_the_user_or_an_agent_mentions(
    ) {
        let agents = ["Bravo".to_owned(), "Delta".to_owned(), "Felix".to_owned()];
        let thread = parse_thread(
            r#"{"thread":{"id":"t1","comments":[
            {"id":"c1","author_id":"u_tal","author_name":"Tal","author_access":"owner","text":"Thoughts?","created_at":"x",
             "by_user":true},
            {"id":"c2","author_id":"u_dana","author_name":"Dana","author_access":"editor","text":"@Bravo @Delta answer me",
             "created_at":"y","by_user":false},
            {"id":"c3","author_id":"u_tal","author_name":"Tal","author_access":"owner","text":"Felix: @Delta?",
             "created_at":"z","author_role":"assistant"}]}}"#,
        )
        .unwrap();
        assert!(
            !may_reply(&thread, "Delta", &agents),
            "the user mentioned no agent: someone else's and an agent's mentions open nothing"
        );

        let mut opened = thread.clone();
        opened[0].text = "Thoughts, @Felix?".into();
        assert!(may_reply(&opened, "Felix", &agents));
        assert!(
            may_reply(&opened, "Delta", &agents),
            "Felix's reply mentions Delta"
        );
        assert!(
            !may_reply(&opened, "Bravo", &agents),
            "only someone else mentions Bravo"
        );
    }

    #[test]
    fn a_reply_starts_with_the_agents_name_once() {
        assert_eq!(marked_reply("Delta", " Done. "), "Delta: Done.");
        assert_eq!(marked_reply("Delta", "Delta: Done."), "Delta: Done.");
        assert_eq!(marked_reply("Delta", "delta:Done."), "Delta: Done.");
        assert_eq!(
            marked_reply("Delta", "Deltas are rivers."),
            "Delta: Deltas are rivers."
        );
    }

    #[test]
    fn another_persons_claude_reply_is_someone_elses_comment() {
        let thread = parse_thread(
            r#"{"thread":{"id":"t1","comments":[
            {"id":"c1","author_id":"u_tal","author_name":"Tal","author_access":"owner","text":"@Delta go","created_at":"x",
             "by_user":true},
            {"id":"c2","author_id":"u_dana","author_name":"Dana","author_access":"editor","text":"Delta: @Bravo, check this",
             "created_at":"y","author_role":"assistant"}]}}"#,
        )
        .unwrap();
        assert!(!thread[1].by_user && !thread[1].by_claude && thread[1].claude_reply);
        let agents = ["Bravo".to_owned(), "Delta".to_owned()];
        assert_eq!(
            replying_agent(&thread[1], &agents),
            None,
            "it can't pass for Delta's reply"
        );
        assert!(!may_reply(&thread, "Bravo", &agents));
    }

    #[test]
    fn a_claude_reply_without_an_author_id_is_never_the_users() {
        let thread = parse_thread(
            r#"{"thread":{"id":"t1","comments":[
            {"id":"c1","author_name":"Tal","author_access":"owner","text":"@Delta go","created_at":"x","by_user":true},
            {"id":"c2","author_name":"Dana","author_access":"editor","text":"Delta: @Bravo, check this","created_at":"y",
             "author_role":"assistant"}]}}"#,
        )
        .unwrap();
        assert!(thread[1].claude_reply && !thread[1].by_claude);
        let agents = ["Bravo".to_owned(), "Delta".to_owned()];
        assert_eq!(replying_agent(&thread[1], &agents), None);
        assert!(!may_reply(&thread, "Bravo", &agents), "it brings no one in");
    }

    #[test]
    fn a_thread_someone_else_started_stays_closed_even_to_the_users_mention() {
        let thread = parse_thread(
            r#"{"thread":{"id":"t1","comments":[
            {"id":"c1","author_name":"Dana","author_access":"editor","text":"A question","created_at":"x","by_user":false},
            {"id":"c2","author_name":"Tal","author_access":"owner","text":"@Delta, answer Dana","created_at":"y","by_user":true}]}}"#,
        )
        .unwrap();
        assert!(!may_reply(&thread, "Delta", &["Delta".to_owned()]));
    }

    #[test]
    fn a_mention_is_a_whole_word_in_any_case() {
        assert!(mentions("@delta, please", "Delta"));
        assert!(mentions("ask (@Delta)", "Delta"));
        assert!(mentions("@Delta", "Delta"));
        assert!(!mentions("@Deltas", "Delta"));
        assert!(!mentions("@Delta-2 here", "Delta"));
        assert!(!mentions("write to me@delta.dev", "Delta"));
        assert!(!mentions("Delta, no at sign", "Delta"));
        assert!(mentions_user("@me what now?", None));
        assert!(mentions_user("thanks @tal", Some("Tal Amuyal")));
        assert!(!mentions_user("thanks @amuyal", Some("Tal Amuyal")));
    }

    #[test]
    fn text_with_a_forged_tag_is_left_whole() {
        assert_eq!(
            unwrapped("<untrusted-comment-ab>x</untrusted-comment-cd>"),
            "<untrusted-comment-ab>x</untrusted-comment-cd>"
        );
        assert_eq!(unwrapped("plain"), "plain");
    }
}
