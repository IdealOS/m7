# idealos agent instructions

These add to, and where they conflict override, `~/projects/AGENTS.md`.

## Branches and worktrees

Several agents now work on this repo at once, so each feature or bug fix gets
its own git worktree on its own branch, and lands on `main` through a pull
request.

- Start every feature or bug fix in a new worktree on a new branch cut from an
  up-to-date `main`. Don't edit, commit or test the work in the main checkout.
- One feature or bug per branch. Unrelated work goes in another worktree.
- Land it with a pull request (`gh pr create`). Never merge a branch into
  `main` locally or push to `main`; `main` changes only by merging a PR on
  GitHub.
- Before opening the PR, bring the branch up to date with `origin/main` and run
  the checks again, so what's tested is what merges.
- When the PR has merged, remove its worktree and delete the branch.

Everything else about git still applies: ask before committing, pushing,
opening a PR or merging one unless told otherwise, and never discard
uncommitted changes.
