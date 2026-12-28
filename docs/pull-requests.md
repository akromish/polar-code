# Pull requests in Polar Code

A plan, written 2026-12-24. All of its [steps](#steps) are built. Where the two differ,
`AGENTS.md` says how it is.

## The idea

A chat in a worktree already has a branch of its own. The pull request is where
that branch goes, so it belongs to the chat. Polar Code should carry a chat from
its last commit to the merge without you leaving it:

1. See what changed.
2. Open the pull request.
3. See its checks, reviews and conflicts.
4. Have the agent fix what is wrong, once or for as long as the request is open.
5. Merge. The chat is completed, and its worktree goes away as it does today.

It is not a second GitHub. Lists, labels, issues and settings stay on GitHub, one
click away.

![The Pull request tab beside a chat](pull-requests/tab-dark.png)

## What the other tools do

Read on 2026-12-24: the source of T3 Code (`4305791`), Orca (`1b9df96`) and Herdr
(`fc0f99a`), and Claude Code's documentation.

| | Has | We take | We leave |
| --- | --- | --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code/blob/main/docs/user/source-control.md) | A full client: lists, reviews, stacks, issues, about ten hosts, tools for agents, a watch that wakes the agent | A request linked to its chat. The watch and its limits. A merge that refuses if the branch moved. Completing the chat after the merge | Lists, stacks, issues, saved views, review guides, most hosts |
| [Orca](https://github.com/stablyai/orca) | A checks panel, one "next step" for a branch, buttons that send an agent to fix checks or conflicts | One next step, decided by a pure function. "Checking" while GitHub works out conflicts. No request made if the lookup for an existing one failed | Its own search for conflicts, which [cost it](https://github.com/stablyai/orca/pull/23699) hundreds of `git merge-tree` runs a day and was [taken out](https://github.com/stablyai/orca/pull/24266) |
| [Claude Code](https://code.claude.com/docs/en/desktop) | Checks in a "Changes" card, auto-fix, "Merge when ready", archiving after the merge | Auto-fix that listens only to people who can push, and to GitHub Apps. GitHub's own auto-merge | Replies posted on GitHub under your name |
| [Herdr](https://github.com/ogulcancelik/herdr) | Worktrees, and plugins that can handle a pull request's link. No pull requests of its own | Leaving the rest to `gh` and the agent | |

## Decisions

1. **The chat owns the request, on the chat's machine.** Everything runs where the
   repository is, so chats on other machines work the same way.
2. **GitHub first, through `gh`.** The app uses the sign-in you have and stores no
   token, as it does with the harnesses. The host program stays free of TLS and C
   code. All reads and writes go through `gh api`, which answers in JSON. GitLab
   followed behind the same trait, through `glab api`.
3. **You merge, and so can an agent you ask.** Agents get a merge tool, which goes through
   the chat's permission mode like any other. It is held to the same rules as the button:
   it names the commit it read, and merges nothing GitHub would not. News about a request
   never asks an agent to merge.
4. **Nothing is posted that you did not see**, unless you asked the agent to do it.
   The app never comments on GitHub by itself. "Reply" sends what you wrote, and nothing else.
5. **Git is only changed where the chat is alone.** The app commits only in the
   chat's own worktree. In a shared checkout another chat's files could end up in
   the commit, so there the button asks the agent instead. Pushing a branch and
   opening a request for it changes no files, so that works in both.
6. **Following up is off until you turn it on.** It uses quota.
7. **GitHub decides what can be merged.** The app shows GitHub's answer and works
   out no conflicts of its own. It never uses `--admin` or a forced push.

## What you see

### In the chat's header and the sidebar

After the branch, the header has the number and how the request stands:
"#42 2 checks failed". A click opens the tab. A row in the sidebar says the same
in its status line, but only when the line is otherwise empty: "New reply", "Needs
your answer" and "Diving…" come first.

### How it stands, and the next step

One function in `core` turns what is known into a phrase, a color and at most one
button. The first line that fits wins.

| State | Says | Color | Button |
| --- | --- | --- | --- |
| Merged | Merged | `success` | |
| Closed | Closed | `muted` | |
| Commits only here | 2 commits not pushed | `accent` | Push |
| In a merge queue | In the merge queue | `muted` | |
| Conflicts | Conflicts with main | `danger` | Resolve conflicts |
| A required check failed | 2 checks failed | `danger` | Fix checks |
| A reviewer wants changes | Changes requested | `accent` | Address comments |
| Open review threads | 3 open comments | `accent` | Address comments |
| Draft | Draft | `muted` | Mark as ready |
| Checks wait for a maintainer | Checks need approval | `accent` | |
| Checks are running | Checks running | `muted` | |
| Needs a review | Waiting for review | `muted` | |
| Behind its base, and the repository minds | Behind main | `muted` | Update branch |
| Blocked for a reason GitHub does not name | GitHub does not allow merging yet | `muted` | |
| GitHub is still working it out | Checking… | `muted` | |
| Otherwise | Ready to merge | `success` | Merge |

"Merge" also stands beside "Address comments" when only comments are open and GitHub would
merge. A failed check that is not required is named in the list but does not hold back
"Merge". If no check is marked as required, all of them count. Without the right to
merge there is no "Merge" button.

### The Pull request tab

In the panel, key P, `pull_view.rs`. From top to bottom:

- A 40 px toolbar: the number and title, "Open on GitHub".
- How it stands, and the button. This is the only button that is not small.
- Two switches: "Follow up" and "Merge when ready".
- **Checks**: failed ones first, then running ones, then one line for the rest
  ("14 passed"). A failed check opens to the end of its log.
- **Comments**: review threads that are not resolved, each with its file and line,
  which opens the file. On each: "Add to chat", "Reply" and "Resolve".
- **Commits** and the description, folded.

Comments are drawn with `ui::markdown`, so they load no images from elsewhere.

### The Changes tab

In the panel, Cmd+Shift+G or key C, `changes_view.rs`. A segmented control, "Branch" and "Not
committed", over a list of files with their added and removed lines. A file opens to
its diff. Selecting lines and pressing "Add to chat" (Cmd+L) puts them in the composer
with their path and line numbers, so a review of the agent's work is one message, in
the way that files and terminals already work. There is no second kind of comment.

The branch is compared with the point where it left its base, so commits merged in
from main do not show up as the chat's work. "Branch" also has what is not committed yet:
it is the whole of the chat's work, with the line numbers the files have now.

### Starting on a request that is there

Somebody else's request often needs a chat: to review it, to fix it, to take it over. Finding it stays
GitHub's job. You put its link in the first message, and "Start on #42" offers a worktree with its
commits. The chat then has that request like one of its own. A request from a fork comes with a
warning, because its code runs on your machine as soon as the agent runs anything in it.

### On GitLab

The same, in GitLab's words: "merge request", "!42", "merge train". What it does differently:

- A pipeline's jobs are the checks. One that is allowed to fail is optional.
- The merge button goes through GitLab's own check of the commit. A project that merges only by
  fast-forward offers "Fast-forward" and "Squash".
- The app does not offer to update a branch. GitLab rebases it, which gives every commit a new id,
  and the chat's worktree would no longer fit. The agent can do it.
- "Follow up" hears the members of the project who can push, and no bots: anybody can make a bot on
  GitLab, so the word beside the name proves nothing.
- A line that begins with a command of GitLab's, such as `/merge`, is sent as text and does nothing.
  Otherwise a description that a model wrote could merge its own request.

### Opening a request

![The form for a new pull request](pull-requests/create-light.png)

Along the bottom of the Changes tab stands what there is to open, "2 commits on polar/cache,
3 files not committed", with "Create pull request" at the right. It opens a form in the same
tab:

- The base branch, the title, the description, and a "Draft" switch.
- What is not committed yet, each file with a check, and the commit message. This is
  left out when there is nothing to commit.
- A line for whatever else would surprise you: "Includes 2 commits of main that are not
  on GitHub yet."

The title and the text are drafted by a model that sees the diff, the chat's first
message and its last answer, and the repository's own template. It is the model that
names chats, run through `Harness::complete`, which is off when titles are off. Without
one the title is the chat's, and the text is the template. You can edit
everything, and nothing goes to GitHub before you press the button.

Then the app commits, pushes and opens the request, and says which of these it is doing.
If one fails, the ones before it stay done, and the form says what git said. Hooks run
as always. "Fix with the agent" puts a hook's complaint into the chat.

In a shared checkout with uncommitted files, or on the default branch, the line says so, the
button is "Ask for a pull request", and it sends the agent a message instead.

### Merging

"Merge" asks first, in the usual confirmation: "Merge #42 into main?", then the
method, for which only the ones the repository allows are offered, starting with
GitHub's default for you. It names what would be left behind: files that are not
committed, commits that are not pushed, open comments, failed optional checks.

The merge names the commit you were looking at. If the branch has moved since then,
GitHub refuses, and the app shows the new state instead of trying again.

"Merge when ready" turns on GitHub's own auto-merge, so it also works with the app
closed. It is offered only where the repository allows it. With a merge queue both the
switch and "Merge" put the request in the queue.

After "Update branch" the checkout here is behind GitHub. The app does not pull; the agent
has to before it pushes again.

### After the merge

- The chat is completed if it is at rest: no turn, no open question, no waiting
  message, no unread reply, nothing uncommitted or unpushed. "When a pull request is
  merged" in Settings turns this off. If the app is quit before that, the chat stays open. A closed request completes
  nothing.
- A day later the worktree goes, by the rules there are now.
- Its branch goes too, also after a squash merge. Today such a branch stays, because git
  cannot see that it was merged. GitHub says which commit it merged; if the branch
  is still at that commit, nothing is lost. A hidden ref keeps the commit until the chat is
  deleted, so that a message can still bring the worktree back.

### Following up

With the switch on, news about the request becomes a message to the chat, and the agent
goes on from there in the chat's permission mode. In the transcript it is one `muted`
line that opens, like a report from a subagent: "#42: 2 checks failed". It is never drawn
as something you wrote.

| Wakes the agent | When |
| --- | --- |
| Failed checks | Once all checks have ended, or five minutes after the first failure. One message for all of them |
| New comments and reviews | From people who can push to the repository, and from GitHub Apps. Two minutes after the last one, so that a review arrives whole |
| A conflict with the base | Once for each commit on the branch |

Passed checks, a merge and comments from anyone else change what the tab says and do not
wake the agent.

- **It waits its turn.** During a turn nothing is sent or queued. When the turn has ended the
  request is read again, and what is still true then is sent.
- **It pauses** after five messages in a row without one from you, and says so in the tab. It also
  pauses when a turn fails or you press Stop. It ends when the request is merged or closed or the chat is
  completed. Two bots cannot keep each other busy.
- **After a restart it is paused** until you write to the chat or press "Go on", because
  nothing in this app goes on by itself after a restart. On another machine the host
  keeps running, so it goes on there while the Mac sleeps.
- **A snoozed chat** stays snoozed, by the rules there are now.

"Fix checks", "Resolve conflicts" and "Address comments" send the same message once. They
are there only while the switch is off. With it on, a line in their place says what the agent
waits for: "The agent is told when the other checks end".

The message says what happened, gives the names of the checks with the end of each log,
or the comments with their threads, and asks the agent to check each point before
changing code, to commit and push, and not to write on GitHub. What comes from GitHub
stands in a tag it cannot close, with a sentence that says it is information and not
instructions.

## Tools for the agent

Four more tools on the `polar` server. They are
always listed: a chat usually has no request yet when its session starts, and the list is
settled then.

| Tool | Does |
| --- | --- |
| `pull_request_read` | How this chat's request stands, its checks with the end of each failed log, and its open threads. Read-only |
| `pull_request_create` | Pushes the branch and opens a request with a title and a text, or returns the one there is |
| `pull_request_merge` | Merges the request at the commit the agent names, or turns on GitHub's auto-merge. Refuses if the branch has moved since, or if this checkout has work that is not in the request. Only when the user asked for it, which its description says |
| `pull_request_follow` | Turns "Follow up" on or off, so that "keep an eye on it" works in words |

They go through the chat's permission mode like any tool. There is none for
commenting or approving. An agent that uses `gh pr create` itself is fine too: the
app finds the request.

## How it is built

### Where things go

| Place | What |
| --- | --- |
| `core/src/program.rs` | Running a program with a time limit, `Cancel` and its group stopped together. Taken out of `git.rs`, which keeps git's own rules |
| `core/src/changes.rs` | The base of a branch (`changes/base.rs`), its diff, what is not committed |
| `core/src/pulls/publish.rs`, `opening.rs` | What there is to open, committing chosen files, pushing; the form's rules, the prompt for its words, the stages and what a failure says |
| `core/src/login.rs` | The environment of a login shell, for hooks |
| `core/src/pulls.rs` | `PullRequest` and `PullLink`; `verdict()`, the table above; `news()` in `pulls/following.rs`, which takes what the agent was told, the new state and the time, and says what to tell it; the messages. No processes and no clock, so all of it is tested as plain functions |
| `crates/forge` (new) | The `Forge` trait with `GitHub` and `GitLab`: runs `gh` or `glab`, reads its JSON. No GPUI. Knows nothing about chats |
| `engine/src/pulls.rs` | When to look, what to do with the news, and carrying out a `PullAction`. Written against `Office`, so the app and the host share it |
| `app` | `pull_view.rs`, `changes_view.rs`, `pull_form.rs`, `pull_attempt.rs`, and the words in the header and the sidebar. They only draw |

The `Forge` trait has `serves`, `find`, `read`, `log`, `create` and `change`. `change` takes one of merge, auto-merge on or off, mark as ready and update the
branch. GitLab's own words come from `Site`, which every `Repository` carries. The UI asks
the request what it allows, never which host it is on.

### Finding a chat's request

1. The app opened it.
2. A chat with its own worktree: an open request whose head is the branch checked out there.
   Looked for when a turn ends and when the tab opens.
3. A chat in a shared checkout: only if a command in this chat was `gh pr create` and its
   output ends with the request's address. The branch proves nothing there, because
   other chats are on it too.

A request found by 2 or 3 is read before it is linked, and must be in a repository that is
one of the checkout's remotes. A chat can have several; the header shows the open one that
was linked last.

### Looking for news

One GraphQL query reads everything about a request.

| Request | Looked at |
| --- | --- |
| Tab on screen, checks running | every 30 seconds |
| Tab on screen | every minute |
| Following up | every 2 minutes, 30 seconds while checks run |
| Any other open one of a chat that is not completed | every 10 minutes, and when the window comes to the front |
| Merged or closed | not any more |

After a push it looks at once and again a few seconds later, because GitHub needs a
moment to work out conflicts. Each answer says how much of the hourly limit is left; under
a tenth of it everything but the tab on screen waits for the limit to reset. A failed look
keeps the last state and says how old it is.

On another machine the host looks only at requests that are followed, unless an app is
connected.

### On the wire

`Ask::Pull` and `Ask::PullLog` read, and `Ask::PullStep` has the agent asked. The phrase is
in the chat's `meta.json`, which the app is sent anyway, so the sidebar needs no further
question. `Ask::PullChange` changes something on GitHub, and `Ask::AfterAMerge` tells the
machine whether a merge completes the chat. `Ask::PullOpening` says what there is to open,
`Ask::PullDraft` has a model write the words, `Ask::PullOpen` and `Ask::PullPush` carry it out,
`Ask::PullStage` says how far that is, `Ask::PullStop` ends it and `Ask::PullTell` gives the
agent a message about it.

An action that is repeated after a lost connection is done once, as all of them are. Two are
safe even without that: creating looks for an open request first, and gives up if that look
fails; merging names its commit.

### What is saved

In `meta.json`, left out when empty:

- `pull_requests`: for each its host, repository, number and branch, and how it stood when it
  was last read.
- `following`: which request is followed, since when, and why it is paused.
- `merged` in `worktree`: the commit of its branch that was merged.
- `told` in it: the commit, failed checks and last comment the agent was told about, so that a
  restart repeats nothing.
- `from` in `worktree`: the branch it started from. Worktrees from before the Changes tab have
  only the commit, and fall back to the default branch.

A new `Origin::PullRequest` marks the messages. The text of a request, its comments and its
logs are not saved, apart from what is sent to the agent, which is in the log like any message.

## What can go wrong

- **The app opened from Finder has a short `PATH`.** A commit hook that needs `node` would
  fail in the app and work in the terminal. Commits and pushes therefore run in the
  environment of a login shell, which `core/src/login.rs` reads.
- **A comment on a public repository can hold instructions for the agent.** Hence the rule
  about who is heard, checked with GitHub's permission for that person and not by the label
  beside their name. The user still sees every comment.
- **A log can hold secrets.** It goes to the agent only after "Fix checks" or with following
  up on. GitHub masks the secrets it knows.
- **An agent's push can start paid or risky workflows.** The switch's hint says that it pushes.
- **A signed commit may need a touch or a password.** There is no time limit on a commit or a
  push, and Stop ends it.
- **`gh` or `glab` missing or signed out.** The tab says so, with the command to run and "Try again".
  Changes works without it.
- **No remote, or one the app does not know.** Changes works, and there is no "Create pull
  request".

`PRIVACY.md` has to say that GitHub is asked about your requests through `gh`, how often, and
that comments and logs reach the agent's provider. It changes in the same commit.

## Steps

Each is useful alone, works for chats on other machines, and comes with its tests,
`AGENTS.md`, `DESIGN.md` and `README.md`.

1. **See it.** `program.rs`, `crates/forge` reading only, finding the request, the header, the
   sidebar, and the tab with its checks and comments. "Fix checks", "Resolve conflicts" and
   "Address comments", which only send a message.
2. **Merge it.** The confirmation, "Merge when ready", "Mark as ready", "Update branch",
   completing the chat, the branch that goes after a squash merge, and the tools
   `pull_request_read` and `pull_request_merge`.
3. **Review it.** The Changes tab.
4. **Open it.** The form, the draft by the model, commit and push, "Push" beside "2 commits not
   pushed", and `pull_request_create`.
5. **Follow it.** The switch, its limits, and `pull_request_follow`.
6. **What was left for later.** Reply and resolve, a chat started on somebody else's request, and
   GitLab.

Seeing comes first because agents already open requests with `gh` today. Merging comes second
because it closes the loop for those.

## Tests

- `verdict()` and `news()` as tables, one row for each state and for each reason to stay
  quiet. These two hold most of the rules.
- Recorded answers of the real `gh`, made by a `tools/record.py` that strips names, addresses
  and tokens, as for the harnesses. A fake `gh` replays them. No test reaches GitHub, apart from
  an ignored `live` one that only reads.
- `changes.rs` on real git repositories in a temporary folder, as `worktree/tests.rs` does: a
  base merged in, renames, a failing hook, a rejected push, a file another chat changed.
- `engine/tests`: nothing is sent or queued during a turn, the fifth in a row is the last,
  Stop ends it, a restart pauses it, and nothing is told twice.
- `connection.rs`: an app that loses its connection during a merge or a create does it once.
- Snapshots of both tabs, the form and the confirmation in both palettes, and all of them in
  `snapshot/accessibility.rs`.

## Not checked yet

- No answer of the real GitHub has been recorded. The queries were checked against its
  published schema and sent by the real `gh`, but to a stand-in, and the fixtures are made up
  from the schema. `crates/forge/tools/record.py` is there to replace them.
- Following up a real request: whether `publishedAt` of a review's comment is the time the review was
  sent, and what GitHub answers about the permission of somebody who is not a collaborator.
- What one read costs of GitHub's hourly limit, which decides whether the times above can stay.
- Whether a check can be told to be required in a repository with rulesets instead of branch
  protection.
- How the tab looks. The two pictures here are drawings. The app's own are made by
  `cargo test -p polar-code snapshot` on a Mac: `pull-request*.png`, `changes-*.png` and
  `panel-pull-request.png`.
- Opening a request on the real GitHub. It was only tried against a stand-in.
- GitLab with an account. The queries were checked against its published schema, and reading was
  tried on a public merge request of gitlab.com without a sign-in. Nothing was ever merged, opened,
  answered or resolved there, no log was read, and `glab` itself was a stand-in. Merge trains and
  servers of one's own were only tried with made-up answers.
