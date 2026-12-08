//! The memory core: `memory/README.md` in an agent's space, which Devora loads into the agent's context at every
//! session start (a launch, a resume, a clear) and after every compaction, through a SessionStart hook (`HOOK`).
//!
//! What the hook prints is [`text`]: a heading, a warning while the core is over its budget, then the core itself, the
//! whole at most `CAP` bytes, since Claude Code injects a hook's output in full only up to about 9,000 characters and
//! replaces a longer one with a short preview. A core that doesn't fit is cut at a line, with a last line saying so.
//!
//! The budget is counted at compaction boundaries, the moments the agent was just asked to sweep its memory: the
//! number of boundaries in a row that found the core over it. At the second, Devora tells the user once, in the
//! agent's user inbox conversation, and the warning tells the agent so from then on. A boundary that finds it within
//! budget starts the count again. The actor counts at the boundary event itself (`compact_boundary`, Devora's
//! compactions and the CLI's own, [`at_boundary`]), so a hook that fails never loses a count or the message.
//!
//! The hook's answer only reads, at every source, and the host answers it (`devora-core`'s `agent_memory_core`): from
//! the budget the launch read (`Space::memory_budget`), then as each boundary publishes it (`SpaceEvent::MemoryBudget`),
//! and the file as it is then. Claude Code holds back its `initialize` reply until the SessionStart hooks have
//! finished, so at a session's start the actor couldn't answer: its loop isn't running yet. A compaction's hook runs
//! during `/compact`, just before the boundary, so the load at the boundary that tells the user carries the line saying
//! so only from the next load on.

use std::path::Path;

/// The command of Devora's SessionStart hook: the Rust `debi`, on the agent's `PATH` from the app's bundle, which asks
/// the app for [`text`] over its IPC server with the agent's key, and prints it.
pub const HOOK: &str = "debi agent memory-core";

/// The memory core, relative to the space.
pub const FILE: &str = "memory/README.md";

/// The core's budget and the cap on what the hook prints, in KB: each is written into every text from here alone.
const BUDGET_KB: usize = 4;
const CAP_KB: usize = 8;
const BUDGET: usize = BUDGET_KB * 1024;
const CAP: usize = CAP_KB * 1024;

/// The core's budget as every text gives it ("4 KB"), the template's `{{memory.budget}}` included.
pub fn budget() -> String {
    format!("{BUDGET_KB} KB")
}

/// How the core has stood against its budget at the compaction boundaries so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    /// The compaction boundaries in a row that found the core over its budget.
    pub over: u32,
    /// The user inbox conversation Devora told the user of it in.
    pub thread: Option<i64>,
}

/// A message for the user, about the core of the agent it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub subject: String,
    pub body: String,
}

impl Budget {
    /// The budget after a compaction boundary that found the core `size` bytes long (0 for none), and the message for
    /// the user when this boundary is the second in a row over it.
    pub fn at_boundary(self, size: usize, agent: &str, core: &Path) -> (Budget, Option<Message>) {
        if size <= BUDGET {
            return (Budget::default(), None);
        }
        let over = self.over.saturating_add(1);
        let message = (over == 2).then(|| Message {
            subject: format!("{agent}'s memory core is over its {BUDGET_KB} KB budget"),
            body: format!(
                "{agent}'s memory core ({}) is {size} bytes, over its {BUDGET_KB} KB budget, and stayed over after \
                 Devora asked for it to be pruned at two compactions. It still loads {} at every session start and \
                 compaction. You may want to look at it, or reply here to tell {agent} what to drop.",
                core.display(),
                // The thread isn't known yet: the message is worded for its longest.
                if head(size, Some(i64::MAX)).len() + size > CAP {
                    format!("only its first {CAP_KB} KB")
                } else {
                    "in full".to_owned()
                },
            ),
        });
        (
            Budget {
                over,
                thread: self.thread,
            },
            message,
        )
    }
}

/// What the hook prints for the core `core` (none when there is no file), with `budget`: nothing for no core or an
/// empty one.
pub fn text(core: Option<&[u8]>, budget: Budget) -> String {
    let Some(core) = core.filter(|core| !core.is_empty()) else {
        return String::new();
    };
    let core = String::from_utf8_lossy(core);
    let size = core.len();
    let head = head(size, budget.thread);
    if head.len() + size <= CAP {
        return head + &core;
    }
    let cut = format!("\n[Cut: the core is {size} bytes; the rest is in {FILE}.]");
    let room = CAP.saturating_sub(head.len() + cut.len());
    let mut end = room.min(size);
    while !core.is_char_boundary(end) {
        end -= 1;
    }
    // At a line's end, when the room holds one.
    if let Some(line_end) = core[..end].rfind('\n') {
        end = line_end;
    }
    head + &core[..end] + &cut
}

/// What comes before a core of `size` bytes: its heading, and while it is over budget, the warning, with the line
/// about the user's message once there is one.
fn head(size: usize, thread: Option<i64>) -> String {
    let mut head = format!(
        "Your memory core ({FILE}), which Devora loads at every session start and after every compaction:\n\n"
    );
    if size > BUDGET {
        head.push_str(&format!(
            "Your memory core is {size} bytes, over its {BUDGET_KB} KB budget: prune it at your next sweep, or now if \
             you are between tasks: move detail into topic files, and drop what is superseded.\n"
        ));
        if let Some(thread) = thread {
            head.push_str(&format!(
                "Devora told your user about this in their inbox (thread {thread}); a reply there reaches you.\n"
            ));
        }
        head.push('\n');
    }
    head
}

/// The core of the space at `space`, as the hook reads it: none when it can't be read.
pub fn read(space: &Path) -> Option<Vec<u8>> {
    std::fs::read(space.join(FILE)).ok()
}

/// Counts a compaction boundary (`Compacted`, Devora's or the CLI's own) against the core as it is now, after the
/// sweep, stores the budget, and tells the user when this is the second boundary in a row over it. A message that
/// can't be posted is logged, and not tried again until the count starts over.
pub(crate) fn at_boundary(
    space: &mut crate::Space,
    user_messages: &dyn crate::user_messages::UserMessages,
    log: &devora_app::log::Log,
) -> Result<Budget, String> {
    let size = read(&space.path).map_or(0, |core| core.len());
    let name = space.identity.name.clone();
    let (mut budget, message) =
        space
            .db
            .memory_budget()?
            .at_boundary(size, &name, &space.path.join(FILE));
    if let Some(message) = message {
        let agent = crate::user_messages::Agent {
            profile: &space.profile,
            name: &name,
        };
        let outgoing = crate::user_messages::Outgoing {
            thread: None,
            kind: crate::user_messages::Kind::Fyi,
            subject: message.subject,
            body: message.body,
        };
        match user_messages.post(&agent, outgoing) {
            Ok(thread) => budget.thread = Some(thread),
            Err(error) => log.write(
                devora_app::log::Level::Warn,
                &format!("{name}: couldn't tell the user its memory core is over budget: {error}"),
            ),
        }
    }
    space.db.set_memory_budget(budget)?;
    Ok(budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADING: &str =
        "Your memory core (memory/README.md), which Devora loads at every session start and after every compaction:";

    #[test]
    fn no_core_or_an_empty_one_prints_nothing() {
        assert_eq!(text(None, Budget::default()), "");
        assert_eq!(text(Some(b""), Budget::default()), "");
    }

    #[test]
    fn a_core_within_budget_is_loaded_under_its_heading() {
        assert_eq!(
            text(Some(b"# Me\n- a rule\n"), Budget::default()),
            format!("{HEADING}\n\n# Me\n- a rule\n")
        );
    }

    #[test]
    fn a_core_over_budget_comes_after_its_warning_and_the_line_about_the_users_message() {
        let core = "x".repeat(BUDGET + 1);
        let shown = text(
            Some(core.as_bytes()),
            Budget {
                over: 2,
                thread: Some(7),
            },
        );
        assert_eq!(
            shown,
            format!(
                "{HEADING}\n\nYour memory core is 4097 bytes, over its 4 KB budget: prune it at your next sweep, or \
                 now if you are between tasks: move detail into topic files, and drop what is superseded.\nDevora \
                 told your user about this in their inbox (thread 7); a reply there reaches you.\n\n{core}"
            )
        );
    }

    #[test]
    fn a_core_past_the_cap_is_cut_at_a_line_and_says_where_the_rest_is() {
        let line = format!("{}\n", "y".repeat(99));
        let core = line.repeat(100);
        let shown = text(Some(core.as_bytes()), Budget::default());
        assert!(shown.len() <= CAP, "{} bytes", shown.len());
        assert!(shown.ends_with(&format!(
            "{}\n[Cut: the core is 10000 bytes; the rest is in memory/README.md.]",
            "y".repeat(99)
        )));
        assert!(
            shown.contains("over its 4 KB budget"),
            "the warning stays first"
        );
    }

    #[test]
    fn the_second_boundary_in_a_row_over_budget_tells_the_user_once() {
        let core = Path::new("/agents/Delta/memory/README.md");
        let (first, told) = Budget::default().at_boundary(BUDGET + 1, "Delta", core);
        assert_eq!((first.over, told), (1, None));
        let (second, told) = first.at_boundary(5000, "Delta", core);
        assert_eq!(second.over, 2);
        assert_eq!(
            told,
            Some(Message {
                subject: "Delta's memory core is over its 4 KB budget".into(),
                body: "Delta's memory core (/agents/Delta/memory/README.md) is 5000 bytes, over its 4 KB budget, and \
                       stayed over after Devora asked for it to be pruned at two compactions. It still loads in full \
                       at every session start and compaction. You may want to look at it, or reply here to tell \
                       Delta what to drop."
                    .into(),
            })
        );
        let (third, told) = Budget {
            thread: Some(3),
            ..second
        }
        .at_boundary(9000, "Delta", core);
        assert_eq!((third.over, third.thread, told), (3, Some(3), None));
        let (pruned, _) = third.at_boundary(BUDGET, "Delta", core);
        assert_eq!(pruned, Budget::default());
    }

    #[test]
    fn the_users_message_says_when_only_part_of_the_core_loads_with_its_warning_above_it() {
        let (_, told) = Budget {
            over: 1,
            thread: None,
        }
        .at_boundary(CAP - 300, "Delta", Path::new("/m/README.md"));
        assert!(told
            .unwrap()
            .body
            .contains("It still loads only its first 8 KB at every session start"));
    }
}
