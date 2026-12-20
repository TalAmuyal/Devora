//! Who a thread's new comments go to: each agent it mentions becomes a follower of the thread and is told of every
//! later comment, its own replies aside; a mention of the user goes to the user.

use std::collections::BTreeSet;

use crate::comments::{self, Comment};

/// What a new comment calls for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Tell `agent` of `comment`; `may_reply` says whether it can answer in the thread.
    Agent {
        agent: String,
        comment: Comment,
        may_reply: bool,
    },
    /// Tell the user of `comment`, which mentions them.
    User { comment: Comment },
}

/// The deliveries for `new` comments (ids) of `thread` (every comment, oldest first), and the followers once they are
/// made: `followers` before, plus every agent a new comment mentions.
pub fn route(
    thread: &[Comment],
    new: &BTreeSet<String>,
    followers: &BTreeSet<String>,
    agents: &[String],
    user_name: Option<&str>,
) -> (Vec<Delivery>, BTreeSet<String>) {
    let mut followers = followers.clone();
    let mut deliveries = Vec::new();
    for (index, comment) in thread.iter().enumerate() {
        if !new.contains(&comment.id) {
            continue;
        }
        followers.extend(
            agents
                .iter()
                .filter(|agent| comments::mentions(&comment.text, agent))
                .cloned(),
        );
        let author = comments::replying_agent(comment, agents);
        let so_far = &thread[..=index];
        for agent in agents {
            if followers.contains(agent) && Some(agent) != author {
                deliveries.push(Delivery::Agent {
                    agent: agent.clone(),
                    comment: comment.clone(),
                    may_reply: comments::may_reply(so_far, agent),
                });
            }
        }
        if comments::mentions_user(&comment.text, user_name) && !comment.by_user {
            deliveries.push(Delivery::User {
                comment: comment.clone(),
            });
        }
    }
    (deliveries, followers)
}

/// The name the user's own comments carry, for `@First` mentions of them.
pub fn user_name(thread: &[Comment]) -> Option<&str> {
    thread
        .iter()
        .find(|comment| comment.by_user)
        .map(|comment| comment.author.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, text: &str, by_user: bool, by_claude: bool) -> Comment {
        Comment {
            id: id.into(),
            author: if by_user || by_claude {
                "Tal Amuyal"
            } else {
                "Dana"
            }
            .into(),
            access: "owner".into(),
            text: text.into(),
            created_at: "2026-12-20T09:40:38Z".into(),
            by_user,
            by_claude,
        }
    }

    fn ids(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn agents() -> Vec<String> {
        vec!["Bravo".into(), "Delta".into()]
    }

    fn told(deliveries: &[Delivery]) -> Vec<(String, String, bool)> {
        deliveries
            .iter()
            .filter_map(|delivery| match delivery {
                Delivery::Agent {
                    agent,
                    comment,
                    may_reply,
                } => Some((agent.clone(), comment.id.clone(), *may_reply)),
                Delivery::User { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_mentioned_agent_follows_the_thread_but_is_not_told_of_its_own_replies() {
        let thread = [
            comment("c1", "@Delta, what about this?", true, false),
            comment("c2", "Delta: it's covered.", false, true),
            comment("c3", "And the tests?", true, false),
        ];
        let (deliveries, followers) = route(
            &thread,
            &ids(&["c1", "c2", "c3"]),
            &BTreeSet::new(),
            &agents(),
            Some("Tal Amuyal"),
        );
        assert_eq!(
            told(&deliveries),
            vec![
                ("Delta".into(), "c1".into(), true),
                ("Delta".into(), "c3".into(), true)
            ]
        );
        assert_eq!(followers, ids(&["Delta"]));
    }

    #[test]
    fn an_agent_brought_in_by_another_agent_is_told_but_may_not_reply() {
        let thread = [
            comment("c1", "@Delta, what about this?", true, false),
            comment("c2", "Delta: @Bravo, can you check?", false, true),
        ];
        let (deliveries, followers) =
            route(&thread, &ids(&["c2"]), &ids(&["Delta"]), &agents(), None);
        assert_eq!(
            told(&deliveries),
            vec![("Bravo".into(), "c2".into(), false)]
        );
        assert_eq!(followers, ids(&["Bravo", "Delta"]));
    }

    #[test]
    fn someone_elses_mention_is_told_without_a_right_to_reply_and_old_comments_are_not_told_again()
    {
        let thread = [
            comment("c1", "Looks fine", true, false),
            comment("c2", "@delta is this right?", false, false),
        ];
        let (deliveries, _) = route(&thread, &ids(&["c2"]), &BTreeSet::new(), &agents(), None);
        assert_eq!(
            told(&deliveries),
            vec![("Delta".into(), "c2".into(), false)]
        );
    }

    #[test]
    fn a_mention_of_the_user_goes_to_the_user_unless_they_wrote_it() {
        let thread = [
            comment("c1", "@me remember this", true, false),
            comment("c2", "Delta: @Tal, done.", false, true),
        ];
        let (deliveries, _) = route(
            &thread,
            &ids(&["c1", "c2"]),
            &BTreeSet::new(),
            &agents(),
            user_name(&thread),
        );
        let to_user: Vec<&str> = deliveries
            .iter()
            .filter_map(|delivery| match delivery {
                Delivery::User { comment } => Some(comment.id.as_str()),
                Delivery::Agent { .. } => None,
            })
            .collect();
        assert_eq!(to_user, vec!["c2"]);
    }
}
