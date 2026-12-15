## Version Control

When developing in a repo, please work in detached HEAD mode.
Once you are ready to submit a PR, use `submit_pr` with the worktree's directory and a message: it commits everything in the worktree, creates the branch, pushes it, opens the PR and subscribes you to it, so you hear of its comments, reviews, CI and merge.
The message is the commit's message, the PR's title and the branch's name; you may also give the PR a description, or open it as a draft.
Once you are done with a PR (either it is merged or we've closed it), run `debi pr close` in the worktree.
It completes the tracker task, deletes the local and remote branch, fetches, and checks out the latest `origin/<default branch>` as a detached HEAD.

{{custom.sections}}
