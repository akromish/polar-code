# Polar Code agent instructions

## Layout and boundaries

- `crates/core`: threads, the event format, the `Harness` trait, the headless
  `ThreadRuntime`, and storage. No UI code, and nothing specific to one harness.
- `crates/harness-*`: one crate per harness adapter. An adapter turns one CLI's
  output into `polar_core::HarnessEvent`s and nothing else.
- `crates/json-rpc`: what the adapters for JSON-RPC agents share: running the
  process, moving lines, one-off calls, and the fake agent their tests run.
  It knows no method names; an adapter gives it a `Protocol`, and a `Wire` if its
  lines are not JSON-RPC, as Pi's are not.
- `crates/harness-testkit`: the contract every adapter must pass.
- `crates/terminal`: the terminal behind a chat's panel. It runs the shell
  on a pseudo-terminal and keeps its screen with Ghostty's libghostty-vt.
  No UI code, and its public types name nothing from Ghostty.
- `crates/ghostty-sys`: builds libghostty-vt from `vendor/ghostty` (a git
  submodule pinned to one commit) with Zig, and generates its bindings.
  Nothing else.
- `crates/browser`: the browser behind a chat's panel, on macOS's WKWebView.
  No GPUI; it hands the app the web view and reports what the page does.
- `crates/mcp`: the agent's tools: the browser, files, and the user's other
  chats. A small MCP server over stdio, the list of tools, and the Unix socket
  that carries each call to the app. No GPUI and no WebKit.
- `crates/engine`: many chats at once, with no window. `Chat` drives one
  `ThreadRuntime`, `Office` holds what an agent's chat tools do, and `Engine`
  runs a whole machine's chats. No GPUI.
- `crates/remote`: chats on another machine. `polar-code-host` runs there; `Link`
  is the app's side. No GPUI and nothing that only macOS has.
- `crates/speech`: dictation. The microphone, the speech model's download, and
  Parakeet, which turns speech into text on this machine. No GPUI.
- `crates/quran`: the Quran from quran.com: signing in, keeping a copy of the
  text and fonts, drawing a font's glyphs, finding a surah or verse, and
  playing a word's recording. No GPUI.
- `crates/releases`: asks each harness's release feed for its newest version. The
  only part of updating that uses the network itself. No GPUI.
- `crates/forge`: reads pull requests from GitHub with the user's own `gh`, and merge
  requests from GitLab with `glab`. It knows
  nothing about chats. No GPUI, and nothing that uses the network itself.
- `crates/scores`: asks OpenRouter's public model list for how well each model does
  as a coding agent. No GPUI.
- `crates/app`: the GPUI window, and the only crate that depends on GPUI.

Put logic in `core`, where it is tested without a window. In `app`,
`thread.rs` feeds session events to the engine's `Chat`, or a machine's news to
its `RemoteChat`, and `thread_view.rs` only
draws; the choices on the home screen are `core`'s `Draft`, and
`home_view.rs` only draws them. The UI decides what to offer from `Capabilities`, never from a
harness's name.

Building needs Zig 0.17 and CMake (`brew install zig cmake`) and the submodule
(`git submodule update --init --depth 1`). The first build of
libghostty-vt takes about two minutes. `ghostty-sys`'s `build.rs` then keeps
the library in `~/Library/Caches/polar-ghostty-sys`, named after everything it
was built from: Ghostty's commit, Zig's version and the options. Every worktree
and profile takes it from there. A `vendor/ghostty` with changes that are not
committed neither uses nor fills that folder. Deleting it is always safe.
`.worktreeinclude` gives a new worktree the build output of the other crates,
but not of ours, which cargo builds again anyway. Do not share one `target`
between worktrees: our crates would overwrite each other's output.

## Code comments

Write no comments, in any language: no line comments, no doc comments, no
docstrings. Names, types and tests carry the meaning. Do not add comments
when editing existing code either. Knowledge that code cannot express goes
in this file, in `DESIGN.md` if it is about the look, or in `DECISIONS.md`.
The one exception is text the program
itself uses, such as the module docstring `record.py` prints as its usage.

## Before handing off

```sh
cargo fmt --all
scripts/one-at-a-time.sh cargo clippy --workspace --all-targets   # no warnings
scripts/test.sh
```

Nothing else runs the tests, so run both of these over the whole workspace once,
when the work is done. Until then check only what you changed:
`scripts/one-at-a-time.sh cargo test -p <crate> <name>`, and `clippy` with
`-p <crate>`. If only documents or scripts changed, neither is needed.

Several chats work in worktrees of this repository at once, and compiling
can keep every core busy. Start every `cargo build`, `check`, `clippy` and
`test` through `scripts/one-at-a-time.sh`, also the ones named elsewhere in this
file. It waits for a turn, then runs the command. There is one turn for every 8
cores and 7 GB of memory, and at least one; `POLAR_CODE_TURNS` sets another number.
`cargo test` gives its turn back once the tests are compiled, so tests of several
worktrees run at the same time: a test must not use a fixed port or a fixed path
outside its worktree. That only works if `cargo test` is the command itself, so do not
wrap it in `bash -c` or `timeout`.
Run one after the other, not side by side. The wait can take minutes, so give
the command a long time limit or run it in the background, and never put `timeout`
in front of the script, because it would count the wait. Do not go around the
script because it waits. Do not start the app or a server through it: that
would hold everyone else up until it quits.

### On Linux

`scripts/setup-linux.sh` puts Rust, Zig, CMake, Ninja and libclang, at versions and
checksums written in the script, into `~/.cache/polar-code/toolchain`, or into
`POLAR_CODE_TOOLCHAIN`. It needs no root and changes no shell's startup files. Zig is
also the C compiler and linker there. Running it again only adds what is missing.
`scripts/test.sh` uses that toolchain by itself; for any other cargo command run
`. ~/.cache/polar-code/toolchain/env` first.

- `scripts/test.sh` runs the whole workspace on a Mac. On Linux the app's window
  tests (`snapshot`) and the test of a real web view are not compiled, and without ALSA's
  development files `polar-code` and `polar-speech` are left out whole. It ends by saying
  what it left out. Repeat that in the hand-off: a pass on Linux says nothing about how
  the app looks or behaves in its window.
- Without ALSA clippy needs `--exclude polar-code --exclude polar-speech` too. On Linux it
  warns about code that only the Mac or the window tests use; a warning about anything
  else you changed still has to go.
- The app has to keep compiling on Linux, or the tests of its logic stop running there. What
  `polar_browser::WebView` gets on macOS it also gets in `unsupported.rs`.
- When a new crate cannot be tested on Linux, `scripts/test.sh` has to name it.

## The harness contract

`crates/harness-testkit` enforces these rules. `Validator` checks a stream of
events against them; `check_harness` drives a real harness through a few
turns and validates what it emits.

1. Turns do not overlap, and every turn ends with exactly one `TurnEnded`.
2. Items and requests only appear inside a turn.
3. An item id is used for one item only, across the whole session.
4. `TextDelta` targets an item that has started, has not completed, and
   is an assistant message or reasoning.
5. `ItemCompleted` keeps the item's kind, and for streamed text the
   completed text equals what was streamed.
6. Harnesses never emit user messages, error items, turn times, switches of
   harness or changes of machine. A failure is reported through `TurnEnded`.
7. A request id is used once. A request about an item names one that is
   still open. An approval offers at least one option. A question offers
   choices or takes typing, and only one with choices takes several.
8. `RequestResolved` names a request that is open.
9. A turn that ends `Completed` leaves no item or request open.
10. A harness that declares `resume` reports its session before its first
    turn ends.
11. A harness only reports a permission mode it declares.
12. A tool call's file changes are well-formed diffs, and its images are
    sent inline with an image media type. Only a thread saves images.
13. A harness takes a message that carries images, files, folders and the
    history of a chat.
14. A harness that declares `rewind` reports its session with a new, non-empty
    `resume_cursor` before each turn that completes ends.
15. A harness that declares `steer` reports each message it takes with
    `SteerTaken`: once, inside the turn the message was steered into. A
    message not reported when that turn ends was not read and never will be.
16. A harness that declares `background` reports what runs outside its turns
    with `BackgroundChanged`, at any time. Each report is the whole list, and
    each entry has a label and an id that is in the list once. An entry may
    have its command and the whole path of the file its output goes to.
    `BackgroundEnded` says how a listed one ended; the next list is without it.

17. A harness that declares `plan` reports the steps it means to take with
    `PlanChanged`, inside a turn. Each report is the whole list, and each step has
    words. The transcript drops the plan when the turn ends.

- Every adapter crate runs `assert_harness_contract` in its tests.
- To change a rule, change the validator, its test and this list in the
  same commit.
- Scripts in `fixtures/` are checked against the contract automatically. A
  script may stop mid-turn but must not break a rule.

## Harness adapters

- Keep protocol knowledge and process handling apart, as `harness-claude`
  does: `translate.rs` turns the CLI's lines into events and is tested with
  no process; `process.rs` only runs the CLI and moves lines.
- Learn a CLI's behaviour by recording it, not from memory.
  `crates/harness-claude/tools/record.py` records a real session and
  sanitizes it. Recordings contain the recorder's paths, MCP servers and
  account details until sanitized; never commit a raw one.
- A new behaviour gets a recorded fixture and a test that replays it. Do not
  hand-write what you think the CLI sends.
- The `live` test is the only thing that may call a real model, and only
  when someone asks for it. It uses real quota.
- A tool call can carry file changes (as a diff) and images. An adapter
  sends images inline; the runtime moves them to files in the thread's
  folder, so the transcript never holds image bytes.
- A tool call can carry a `description`: one line the model wrote about it as
  part of the call. Nothing asks a model for one. Claude Code sends it with
  most commands and subagents, but in some sessions with none, and OpenCode
  with commands; Codex sends none. `ItemKind::description` cleans it up, and
  the step's line shows it instead of the input. It is the model's word for
  what a command does, so an approval and an opened step always show the
  command itself. An MCP tool's `description` is an argument like any other,
  so the Claude adapter leaves it out.
- A message (`core`'s `Message`) carries its text and its uploads: an image
  with its bytes, or a file or folder by path. An image is known by its
  bytes, never by its name, and only PNG, JPEG, GIF and WebP up to 30 MB
  count as one; anything else goes by path. The composer always offers
  attachments, so every adapter must deliver them (rule 13).
- Claude Code gets an image as a base64 block and a file or folder as an
  `@"path"` mention, which it reads without asking permission, also outside
  the working folder. Mentions are only read from the last block, so the
  text goes after the images. A mentioned image over a few megabytes is
  dropped without a word, which is why images go inline; the CLI shrinks
  those itself. It does not read a mention whose name holds `#` or `"`, or
  a very long file; the path is still in the text for the model to open.
- An image pasted, dropped or picked with the paperclip once a text has begun leaves
  `[Image N]` at the cursor. Pasting replaces what is selected; the other two put the
  mark after it. N is its place among the message's images. `core`'s `image_marks` finds the
  marks, and renumbers or removes them when an image is taken away; words that look
  like one but name no attached image are only words. Every adapter names each image
  by the same number, and `MARKS_EXPLAINED` tells the model what the marks mean, only
  in a message that has one.
- The text also names the original of an attached image, so the agent can
  work on the real file. An original in the temporary folder is left out:
  a dragged screenshot thumbnail is gone moments later.
- Never write to a CLI's stdin on the caller's thread. An image makes a line
  of megabytes, and the write would hold the window until the CLI reads it;
  `process.rs` has a thread that writes.
- What the CLI makes of a message can be seen without a model: point it at
  a local server that answers like the API (`ANTHROPIC_BASE_URL`, a made-up
  key and an empty `CLAUDE_CONFIG_DIR`) and read the request it sends.
  `record.py --attach` records a message with attachments, and
  `record.py --local-api` answers the CLI from the script itself, for a
  recording that needs no model.
- Editing a sent message rewinds the chat to before it. Each user message
  keeps where the session stood when it was sent (`sent_from`, a
  `SessionRef`). `ThreadRuntime::rewind_to` stops the session, cuts the
  transcript there, puts that `SessionRef` back as the chat's own and hands
  the message back for the composer. The next session starts with
  `SessionOptions::rewind`. The first message needs no `rewind` from the
  harness, because the chat then starts a new session. Later ones can be
  edited only where a cursor was recorded, so not in turns older than this
  feature. Files the agent changed are never put back.
- Claude Code rewinds with `--resume <session> --resume-session-at <uuid>
  --fork-session`: it carries on in a copy and leaves the old session whole.
  The place is the `uuid` of the last `assistant` or `user` line that is not
  a subagent's. The copy keeps the old uuids, so a cursor from before one
  rewind still works after it. Pass the two extra flags only for a rewind,
  or every reopened chat would make a new session.
- A harness lists its models in `Harness::models`: for each, the reasoning
  levels it supports in this app's own terms (`Effort`), which level it
  uses by default, whether it is the default model, and its on/off
  switches (`Toggle`). Ask the harness for all of it; do not hard-code a
  list or a default. A model with levels and no default level starts on a level
  of its own that has no name here: `ModelPick::effort_stops` then has a first
  stop that leaves the level to the model, which the slider calls "Auto". `models` may start a process, so the app calls it off
  the main thread and the home screen works before it answers.
- The UI never shows the word "default" as a choice. It shows the model and
  level that will be used and badges the harness's defaults. The chat is
  started with them spelled out.
- A switch is whatever the harness declares; the UI draws it from its name
  and never knows what it does. Switches are not carried from one chat to
  the next, because one may cost money.
- Claude Code answers all of this on its control channel with no model
  call: `initialize` lists the models, and `get_settings` reports the model
  and effort in effect, so setting each model in turn and asking again
  gives each model's default effort. Its list has an entry named `default`
  that only points at another model; the adapter leaves it out and marks
  the model it points at. `record.py --models` records the exchange and the
  fake CLI replays recorded answers in order. Ultracode and fast mode are
  switched on with `--settings`.
- `Harness::full_access_still_asks` is one sentence about what a harness asks for
  even in full access, or nothing if it asks for nothing. The permission menu shows it,
  and a chat in full access says it above its first message (`ThreadView::still_asked`);
  the app knows no such cases itself. Claude Code's sentence was checked against the CLI:
  ask rules in its settings, plan mode and its `rm` check on the chat's folder, the home
  folder and top-level folders all still reach the app in `bypassPermissions`. No flag
  takes them away without the app answering for the user or dropping the user's deny
  rules too, so do not look for one again. Claude Code can also
  refuse the mode, when its settings forbid it: it answers `set_permission_mode` with
  an error or starts in another mode. The adapter then reports the mode the session is
  really in, and the runtime says that the harness did not take the one that was asked
  for. `record.py --refuse-full-access` records it.
- Chats are named by a model. `core`'s `title` module decides everything:
  which harness (the one `settings.title_model` names, else the default harness,
  or the chat's own when the default is "Last used"), which model
  (`settings.title_model`, else the harness's `Harness::title_model`), the prompt,
  and how a reply is cut down to a title. Settings offers every harness that has a
  `title_model`. A `title_model` that is only a model's name, as older versions
  wrote it, still means that model on the default harness. A harness only runs the prompt, through `Harness::complete`.
  The first line of the first message is the title until the reply comes;
  a title is only replaced if it is still that first line, and naming does
  not move the chat in the sidebar. A failed naming is silent.
- `complete` must not look like a chat to the user's own setup. For Claude
  Code it runs with no tools, no MCP servers, no slash commands, hooks
  switched off and no saved session (`translate::complete_args`). Not
  `--bare`: it reads no OAuth login, so it fails for subscription users.
  `record.py --complete` records with the same flags; change both together.
- The model, reasoning level and switches are chosen before a chat starts
  and saved in its `meta.json`. A chat can change them later, if the harness
  declares `switch_model`; the change
  is sent to a running session (`Session::switch_model`) and saved, so a
  resumed session starts on it. Claude Code takes `set_model`, then
  `apply_flag_settings` with the level and every switch (a null level puts
  the model back on its own default). It answers both on the control
  channel, but the adapter does not read the answers, so a refusal is not
  shown.
- A chat can move to another harness (`ThreadRuntime::switch`). `core`'s
  `handoff` module decides what the next one is told; an adapter only delivers
  `Message::history`, in a block of its own before the text. The rules below
  come from how T3 Code and Orca do it; `core/tests/switching.rs` tests them.
  - A pick is only a pick until a message is sent. That message carries the
    history and puts one `HarnessSwitched` in the transcript before it, so
    picking around leaves no trace.
  - While a turn runs the switch waits for its end (`next`, not saved), and
    what is sent meanwhile waits in the queue for the next harness. It does not
    happen while the harness has work running in the background, which would be
    killed: the user is told, and the queue pauses.
  - The session left behind is kept in `parked` with the last item it saw.
    Going back resumes it and hands over only what came after that item. A
    harness without `resume` gets the whole chat again. A rewind takes a parked
    session back to its cursor if it went on after that item, or forgets it if the
    harness cannot `rewind`: it may have read what was cut.
  - `handoff` in `meta.json` stays until a turn shows that the history was read
    (`was_read`), so a first turn that fails on a missing sign-in does not lose
    it. A slash command does not count: some never reach the model.
  - The history is an excerpt with a limit: the first request and the latest
    exchange first, then the rest from the newest back, with short pieces of
    tool calls and no reasoning. If something was left out it names the chat's
    `log.jsonl`, where the agent can read it.
  - It says that it is background and not a request, and nothing in it can
    close its tag. Claude Code does not read `@"path"` mentions in it, because
    it is not the last block. `record.py --history` records this.
  - The level goes along if the new model has it. Switches never do.
  - A message sent to an earlier harness can be edited too. The chat then stays
    on the harness it is on now, which gets what is left as history.
- A chat works in a folder that was picked for it, or in a folder of its own.
  Any folder can be picked. `repo` in `meta.json` is only its name, for the
  chat's header; `working_dir` says where it is. The picker offers the base
  folder (`working_dir` in the settings), its visible subfolders, the folders
  that earlier chats were started in, and macOS's own dialog, which can also
  make a new folder. `Draft::folders` puts them in order. Without a base folder
  only the last two are offered. A new chat starts on the choice of the chat
  created last. `None` is a full choice and is remembered like any other: never
  require a repo or warn about its absence. A remembered folder that is gone is
  dropped when the home screen opens. Starting in a picked folder that is gone
  is an error, because an empty folder in its place would look like lost work.
  A chat cannot change its folder.
- A chat with no repo works in a folder of its own, which `core`'s `own_folder`
  module makes and gives up. `core/tests/runtime.rs` tests it.
  - It lives in `chat_folders` from the settings, or in `polar-code` in the
    home folder: visible, because what an agent writes there is the user's, and
    without spaces in the path. Nothing is made before a chat needs it.
  - The chat makes it with its first message, not the home screen, so it is
    also made on another machine, in `polar-code` in the home folder there.
    `wants_folder` in `meta.json` says it is still to be made, inside
    `working_dir`. It is named after the chat's title, as a worktree is. A
    message that cannot be sent leaves no folder behind.
  - Never give it a path that a chat names as its `working_dir`, also when
    that folder is gone, or the old chat would come back into the new one's
    files.
  - `own_folder` says that `working_dir` was made for this chat, and only that
    chat gives it up. A subagent works in its parent's and a side chat in the folder
    of the chat it stands beside; neither has an `own_folder`.
  - Deleting the chat removes the folder only if it holds nothing
    (`ThreadStore::delete`). Finder's `.DS_Store` counts as nothing. Never
    remove one that holds something: it is the user's work.
  - A chat's own folder and a worktree are never offered as a place to start
    (`started_in` in `draft.rs`). A chat in a worktree counts for the folder
    its worktree was made from.
  - A chat from before all this with no `repo` worked in the base folder of its
    time. It counts for the base folder if that is still the base, so the next
    chat starts there too. `workspace` in the data folder, which chats shared
    when no base folder was set, is not offered: those chats stay there, and
    new ones get a folder of their own.
- A chat can start in a git worktree of its own, which `core`'s `worktree`
  module makes and removes. The harness is only started in that folder and is
  told nothing. The home screen offers it when `Source::of` finds a git
  repository with a commit; it is off for every new chat. The rules below come
  from how T3 Code and Orca do it; `worktree/tests.rs` tests them on real git.
  - It lives in `.polar-code/worktrees/<repo>/<name>` beside the repository:
    hidden from the repo picker, without spaces in the path, on the same disk
    so that copies are cheap, and under the same `AGENTS.md` as the repository.
  - The chat makes it, not the home screen. `wants_worktree` in `meta.json`
    says it is still to be made: the first message then waits in the runtime
    (`preparing`) as a running turn, `Sent::worktree` is the `Order` to carry
    out off the main thread, and `ThreadRuntime::worktree_made` takes the result
    and starts the session. Stopped or failed, the message is withdrawn and goes
    back to the chat's composer, and the next one sent tries again. If only the
    harness fails to start, the chat keeps its worktree.
  - The branch is made first, in a step of its own, so undoing a failure never
    deletes a branch somebody else made. A failure or a stop undoes everything.
  - It starts from the branch that is checked out. Uncommitted changes stay behind,
    which the home screen says.
  - `worktree/upstream.rs` first fetches that branch's upstream, and only that one, for at
    most 30 seconds. The worktree starts there if the branch here is only behind it. If
    the branch has commits that are not there, it starts from the branch, so that they are
    never left out without a word. Only the remote-tracking ref moves: never the user's
    branch or checkout. A branch with no upstream on a remote asks nobody.
  - A fetch that fails does not stop the chat. It starts from the newest commit known here,
    and the chat says that it may be out of date. T3 Code and Orca fetch too, but T3 Code
    leaves out commits that were not pushed.
  - A repo that was carried from another machine starts at the commit that came along, and
    a worktree that is brought back where it was. Neither fetches this way.
  - Ignored files are copied only when the repository's `.worktreeinclude`
    names them, and git itself reads that file. Submodules are filled in only
    if the original has them, from the original's own copy, so nothing is
    downloaded. Their `origin` is then set back to the original's, and git asks
    that remote only for a commit the original lacks. A problem with either is
    shown in the chat and does not stop it.
  - `Worktree::fate` says what deleting the chat does to the worktree.
    `Worktree::remove` asks again right before it removes anything. It stays if
    it holds a file that is not committed, an ignored file that differs from
    the original's, commits on no branch, work in a submodule or a lock, and
    also if any of that cannot be checked. Never add `--force` to get past it.
  - Its branch goes only if its commits are on another branch, a remote branch
    of another name or a tag. A squash-merged branch looks unmerged, so `Worktree::merged`
    keeps the commit GitHub merged, and the branch goes if all its commits are in that one.
    While the worktree is only put away, its tip stays under `refs/polar-code/merged/<branch>`,
    so that the next message can bring it back. Deleting the chat drops that ref.
  - The folder is renamed aside before it is deleted, so it goes whole or not
    at all. `finish_removals` deletes what a quit left half done, beside the
    base folder and beside every repository a chat has a worktree from. Never run
    `git worktree prune`: it forgets worktrees on a disk that is not mounted.
  - A completed chat gives its worktree up after a day (`worktree::due`), if
    `Fate` says that nothing would be lost. `workspace/worktrees.rs` looks at start
    and every hour, and says nothing about one that stays. It is not touched while a
    chat works in it, has work in the background, a terminal in its panel or a
    session that could not be resumed, or was active in the last day.
    With `completed_worktrees` on `keep` none is due (`worktrees_due`), but one that
    is away still comes back.
  - Putting one away has an order that must stay: `ready_to_go` looks at it off the
    main thread, `left_at` (its commit and branch) is saved in `meta.json`, the
    folder is renamed aside on the main thread, and `SetAside::finish` does the
    rest off it. So a message sent at any moment finds the folder whole or gone.
  - The next message brings it back at the same path, which a harness needs to
    resume its session. It waits like the first message of a new worktree
    (`Work::BringBack`, `Preparing::MakingAgain`). `Worktree::start` decides where
    it goes on: what git still has registered, then `left_at`, then its own branch.
    A branch that is gone is made again at the commit. With none of them it is an
    error that says which branch to make. This also covers a folder deleted by hand.
  - Stopping that leaves a worktree that is already whole, because another chat may
    have started in it. If it fails, nothing is left, and the next message tries again.
  - Never give a new worktree a path that a chat names in its `meta.json`
    (`named`), or the old chat would come back into the new one's files. Older
    versions did, so two chats can name one path: it belongs to the one made later
    (`worktree::holder`), and only that one puts it away or deletes it.
  - A subagent without a worktree of its own works in its parent's. It has no
    `worktree` in its `meta.json`, and its message brings the parent's back.
- Run git through `core`'s `git.rs`. It clears variables such as `GIT_DIR`,
  never waits for a password, has a time limit or a `Cancel`, and stops git
  together with the programs git started. It blocks, so call it off the main
  thread.
- The rules for which model, level and switches are in effect live in
  `core`'s `ModelPick`, shared by the home screen's `Draft` and by a chat.
  The menu that shows them is the `ModelPicker` in `model_menu.rs`, shared by
  both screens: a screen gives it an `Offer` and carries out the `Change` it
  answers with. The search, the list and the
  frame of that menu and of the repo menu are `search_menu.rs`. The model menu's
  height comes from all the harnesses it offers (`Offer::menu_height`), never from
  the one that is looked at, or it would jump.
- The model menu shows a coding score beside a model. `core`'s `scores` module reads
  the list and says which score is a model's, `crates/scores` asks for the list,
  and the app's `KnownScores` decides when: at the start and then once a day, or an
  hour after a failure. Nothing is saved.
  - The score is Artificial Analysis's Coding Agent Index, 0 to 100, which OpenRouter's
    `/api/v1/models` carries and which needs no key. It is the model's best over the
    agents and reasoning levels they tried, so it does not follow the slider, and the
    hint says so.
  - A model is matched by its whole id or whole name, never by a part of it. Claude Code
    calls a model `opus` and names it "Opus 5.6", so the name counts too. A model without
    a match shows no score: never show a guess or the score of a version near it.
  - Artificial Analysis has to be named wherever a score is shown, which is what the line
    under the list is for. Do not put scores into this repository or a build: their
    terms restrict redistribution. The tests use made-up lists.
  - Time to first token and speed are left out. OpenRouter gives them only to a caller
    with a key, and they would be those of its own routes and not of the user's plan.
  - With `model_scores` off nothing is asked and nothing is shown.
  - `CodingScores::best_first` sorts a harness's models. Models with the same score or
    none keep the harness's order. `KnownScores` holds the `ModelOrder` for all model
    menus, and the workspace saves it as `model_order`. Only what the menu lists is
    sorted (`Offer::listed`); `ModelPick` always gets the harness's own list.
  - `cargo test -p polar-scores -- --ignored live` asks the real list. It uses no quota.
- A harness that can say how much of its plan is used declares `usage` and
  answers `Harness::usage` with its limits (`UsageLimit`). The usage screen
  asks each time it opens, off the main thread. Pace is worked out in
  `core`'s `usage` module; an adapter only reports the numbers.
- Claude Code answers `get_usage` on its control channel, with no model call
  and no `initialize` first. `skip_behaviors` leaves out a scan of the
  user's sessions. The adapter reads only `rate_limits.limits`; an account
  without a plan has `rate_limits` null, which is no limits and not an
  error. The CLI does not say how long a window is, so the adapter knows
  that a session is 5 hours and a week 7 days. `record.py --usage` records
  it with the flags in `translate::USAGE_ARGS`; change both together.
- A question (`RequestKind::Question`) offers choices, takes typing, or
  both, and may take several choices. It is answered with
  `Response::Answer`, a list. Claude Code asks with its `AskUserQuestion`
  tool: a `can_use_tool` request whose answer is an `allow` with `answers`
  added to the input, keyed by the question's text. One call can hold
  several questions; the adapter opens one request for each and replies
  when the last is answered. Allowing the call without `answers` tells the
  model that nobody answered.
- Claude Code sends thinking as text only with `--thinking-display
  summarized`; without it the blocks arrive empty.
- Codex is driven over `codex app-server`. The four permission modes are
  pairs of an approval policy and a sandbox (`harness-codex`'s
  `translate.rs`), sent with each turn, so a changed mode or model applies
  from the next message, not to the turn that is running. Its approval of an
  MCP tool arrives as `mcpServer/elicitation/request`. Its questions are
  still behind a feature flag of its own: the adapter answers them if they
  come, and does not switch the flag on.
- Pi is driven over `pi --mode rpc`: JSON lines with a `type`, no JSON-RPC.
  `translate::parse` turns them into `Incoming`.
  - It never asks before it does something, so the only mode declared is full access.
    An extension of the user's may ask, which becomes a question.
  - A model's id is `provider/id`, and an OpenRouter id has slashes of its own, so only
    the first slash divides. The model and level are set before the next prompt, each
    after the answer to the one before, and only for that session.
  - A turn ends at `agent_settled`, not at `agent_end`, after which Pi may retry. An
    `abort` sent before `agent_start` is lost, so it is sent again then. A steer sent
    while nothing runs would wait for the next turn, so it is held until `agent_start`.
    `clear_queue` takes back what was not read.
  - `tools/record.py` runs the real Pi against a local server that plays the model, in
    an empty home. It has a fake agent of its own, because `json-rpc`'s goes by `method`.
- `harness-acp` is one adapter for any agent that speaks the Agent Client
  Protocol. OpenCode is built in; others come from `acp_agents` in the
  settings. Prefer a harness's own protocol where it has one, because ACP
  has no permission modes (so none are declared, and no menu is shown), no
  way to run a prompt outside a chat (so no titles, but for OpenCode), and
  reports reasoning levels only for the model in use.
- An ACP agent lists its models only in answer to a session. `ask::models`
  therefore keeps a single session in a folder of its own under the temporary
  folder and resumes it each time. For the levels it sets each model in turn in
  that session and reads what the agent then offers, about 10 ms a model with
  OpenCode, and puts the session back on the model it was on, because that one
  is what the list marks as the default. A model it could not ask in
  `LEVELS_WITHIN` has no levels.
- OpenCode starts every model on the level `default`, which is none of this app's
  levels, so its models have no default level. A level that is no longer wanted
  is set back to `default`.
- OpenCode names chats with `opencode run --agent title`: its own hidden agent
  with a short prompt, so a title costs one small request. The app's
  instructions go in the message, before the text. Its title model is
  the default model of the last listing, so it has none before the models are
  listed. `opencode::without_tools` denies that agent every tool through
  `OPENCODE_CONFIG_CONTENT`, which OpenCode merges over the user's own config:
  with a `permission` setting of the user's the agent would otherwise get tools.
  `--title` keeps OpenCode from asking a second model for a title of its own,
  `--standalone` from leaving its background service running, and the session is
  deleted afterwards. A message that starts with `-` would be read as a flag, so
  the instructions come first. `record.py` records `complete` with the same
  arguments; change both together.
- `json-rpc`'s fake agent answers a method that was recorded several times in
  the order it was recorded, then with the last answer.
- OpenCode's own diff of an edit is cropped and starts at line 1. The
  adapter keeps whichever diff of the edit compared the most lines.
  OpenCode also asks for `fs/write_text_file` after an allowed edit though
  the adapter does not offer it; it is refused, and OpenCode writes the
  file itself.
- The recorders for Codex and ACP run the real CLI against a local server
  that plays the model, in an empty home. They need no account and use no
  quota, so record as often as you like.
- A message sent while a turn runs is a follow-up (`core`'s `FollowUp`):
  steered into the turn (`Session::steer`) or queued for after it. Both wait
  in the chat's queue (`ThreadMeta::queue`, `Queued`). A steered one leaves it
  at `SteerTaken` and joins the transcript there, marked `steered`. One the
  turn never took goes out as a turn of its own, like a queued one. The setting
  says which of the two is meant, and Command-Return or the button beside Send does
  the other for one message. The
  runtime decides all of this; `thread.rs` calls `send_next` after each event.
- The queue sends one message per turn. Stop, a failed turn and a restart
  pause it, so nothing goes out that the user may have thought better of;
  the next message the user sends resumes it. A harness without `steer`, and
  a refused `steer`, queue instead.
- A steered message has no `sent_from`, so it cannot be edited afterwards.
  It does not end the running turn for `fold::Layout`.
- Claude Code takes a steer as a `user` line with a `uuid` and `priority:
  "next"`, and reports it in `command_lifecycle` lines: `queued` at once,
  `started` when read. During a tool it is read after the tool, in the same
  turn. A long command would hold it up for as long as it runs, so the adapter
  asks the CLI to go on without it, as T3 Code does: `background_tasks` with the
  call's id, which is what Ctrl+B does. The CLI answers `backgrounded: false`
  until the command has run for about three seconds, so `process.rs` asks once a
  second while a steer is unread (`Translator::move_aside`), at most 15 times a
  call. The call then ends with "manually backgrounded by user" and the command
  is background work like any other. Only the chat's own `Bash` calls are asked
  about: a subagent already starts in the background, and no other tool can
  move. Nothing is interrupted. `record.py --move-aside` records this. During the last reply it is read after the `result`, in a second turn
  of the CLI's own, so the adapter holds the first `result` back and the app
  sees one turn. An unread steer would run by itself after an interrupt, so
  the adapter sends `cancel_async_message` first. A CLI that sends no
  `command_lifecycle` is asked `get_settings` after the `result`; its answer
  stands for "read". `record.py --steer` and `--stop-steer` record this.
- Codex takes `turn/steer` with the turn's id. It cuts off a reply it is
  writing, with no `item/completed`, so the adapter completes that item with
  the text it has. The `userMessage` item with our `clientId` says it was
  read. One not read before an interrupt is dropped by Codex.
- OpenCode takes a second `session/prompt` during the first and answers both
  when the turn ends. It never says when it read the second, so the adapter
  reports it at the next step it sees, or at the end. After a stop OpenCode
  keeps an unread one in its history, so it counts as taken. No other ACP
  agent has been recorded doing this, so only OpenCode declares `steer`.
- A harness may start a turn without a message, when work it left in the
  background ends. The runtime times such a turn from its `TurnStarted`.
- Background work (`BackgroundTask`) lives only as long as its session. The
  runtime turns the harness's lists into runs with times (`BackgroundWork`),
  ends them all with the session, and keeps the last 20 that ended until the
  app quits. Nothing of it is saved. It does not make
  a chat `is_working`, because no turn runs: the chat's `Activity` is then
  `Background`. The sidebar keeps such a chat in "Running" until the work ends,
  also if it is a server, but a report to another chat does not wait for it.
  `Session::stop_background` stops one; the harness's next list says so.
- Claude Code sends the whole list in `background_tasks_changed` each time it
  changes, before the tool call that started a command has its result. That
  result names the command's id and its output file (`backgroundTaskId`,
  `backgroundOutputPath` in `tool_use_result`), so the adapter then sends the
  list again with both. `task_notification` says how one ended, right before
  the list without it; it also comes for work that was never in the list, which
  the adapter ignores. When a command ends by itself the CLI
  starts a turn to report it; after `stop_task` it does not. An interrupt with
  no turn running leaves background work alone. `record.py --background` and
  `--stop-background` record this with `--local-api`.
- Claude Code has no checklist of its own to report. The one in Claude's desktop
  app is an MCP tool of that app, so this app offers one too: `plan_update` on the
  `polar` server. `core`'s `plan` module reads its input, for the server, which
  tells the model about a mistake, and for the adapter, which makes the call a
  `PlanChanged` instead of a step. The app itself does nothing with the call.
  The adapter reads it because only it can tell a subagent's call from the chat's.
- The CLI loads MCP tools on demand, and a model does not go looking for a
  checklist. `_meta` with `anthropic/alwaysLoad` puts this one in every prompt, so
  its description costs tokens in every chat: keep it short. `--allowedTools`
  names it, and only it, so that nobody is asked whether they may see a list.
  `record.py --local-call` recorded the `plan` fixture.
- The server lists `plan_update` only when started with `PLAN_FLAG`, which the
  runtime adds for a harness that declares `plan`. Codex and OpenCode have plans of
  their own that their adapters do not read yet; they should report those with
  `PlanChanged` rather than be given the tool.
- A harness says what is installed (`Harness::installed`), where its newest version
  is named and who updates it (`way_to_update`). `core`'s `update` module holds the
  rules; `crates/releases` looks the version up; `updates_view.rs` draws the offers.
  The rules come from how T3 Code and Orca do it.
  - The app updates only an install that keeps its versions side by side
    (`How::ByTheApp`): Claude Code's own installer and Codex's. A chat at work then
    keeps the files it started from. npm, Homebrew and OpenCode replace them in
    place, so the app only shows the command (`How::ByHand`).
  - The path behind the links says how it was installed. A path that is not known for
    certain gets no offer, and neither does one that names a single version.
  - An update worked if the version is now the wanted one, whatever the exit code
    was. With `DISABLE_UPDATES` Claude Code changes nothing and exits with 0; the
    adapter then offers nothing.
  - Only an older version gets an offer. With `autoUpdatesChannel` on `stable`,
    `claude update` goes back to an older version than the one installed.
  - An installer runs in its own process group with its output in a file, so quitting
    the app does not break it off.
  - After an update the models are listed again, and each open chat of that harness
    ends its session once it `is_at_rest` (`Chat::harness_updated`), so its next message
    resumes on the new version. One that cannot resume keeps its session.
  - Another machine only says what is installed there (`Ask::Installed`) and runs its
    own updater (`Ask::Update`). The feed and the command to copy come from the app's
    adapter, never from the machine, which is not trusted. A machine asks no feed.
  - The host runs one update of a harness at a time and is not idle meanwhile, so it is
    not replaced during one. A lost connection does not stop an update or repeat it.
  - A failed update is followed by another look, because the machine may have finished
    it after all.
  - With `update_checks` off no feed is asked and nothing is offered.
  - The `update*.txt` fixtures are what the real installers printed.
    `cargo test -p polar-releases -- --ignored live` asks the real feeds. It uses no
    quota. Run it after changing a feed.
- Permission modes are this app's own four terms (`PermissionMode`). An
  adapter maps them to its harness's names and declares only the ones the
  harness really enforces. Never imitate a mode the harness lacks by
  answering requests on the user's behalf.
- The default permission mode is a setting (`PermissionChoice`): one mode,
  or Last used, the mode of the chat with the newest activity. Absent means
  Ask. Every new chat starts on it again; a mode picked on the home screen
  is for that chat only.

## Changing the UI

- `DESIGN.md` is the design language: what each color, size, radius and
  word is for, and how the mark is built. Read it before adding or
  restyling anything a person sees, and follow it for new work. Its last
  section lists where the app does not match it yet; remove an entry when
  you fix it. A change to the look that the guide does not cover goes into
  the guide in the same commit.
- The mark and the app icon are in `crates/app/assets/brand/`. Draw the
  mark with `ui::mark`, and with `ui::working` where a harness is working:
  it is the same mark with its lines pulsing, and the only looping animation
  in the app. It stacks `mark-tip.svg` and `mark-lines.svg`, which together
  must match `mark.svg`.
  `dock_icon.rs` shows the app icon in the Dock while the app runs, through
  AppKit. Besides it only `about.rs` and `ui/thin_text.rs` call the platform directly.
- `menu_bar.rs` holds the menus, and their actions that no other part has. The Edit menu is
  `ui::edit_menu`, with the library's own actions, so a view that copies or pastes by itself
  has to handle `ui::CopyText` and `ui::PasteText`. macOS sends them to a web page by
  itself. A shortcut in there also goes into `menu_bar::reserve`.
- `ui/diagram.rs` draws Mermaid with the crate `mermaid-rs-renderer`, off the main thread. A
  block is drawn only once its fence is closed, or it would change with every word. A
  picture that names another file or address is refused, and what cannot be read stays a code
  block. Bold marks around a node's name, which models write, are taken out first.
- `cargo test -p polar-code -- --ignored readme_pictures` writes the pictures at the top of
  the README from the off-screen window, and draws the window's corners and buttons on them.
- A color that carries text must pass the contrast test in `theme.rs` on
  every ground it is drawn on. When a color is used for text somewhere
  new, add that pairing to the test.
- Third-party widgets (`gpui_component`) are used only inside
  `crates/app/src/ui/`, wrapped in types this app owns such as `TextInput`.
  The rest of the app must not name that library; a test enforces this. To
  use another of its widgets, add a wrapper in `ui/` and use the wrapper.
- Text from a model is untrusted. Draw it with `ui::markdown`, which renders
  no HTML and loads no remote image. Nothing a model writes may make the app
  send a request by being displayed.
- Colors come from the functions in `crates/app/src/theme.rs`, which answer
  for the palette in use. There are two palettes, dark and light: a new
  color goes in both. The palette is chosen per thread, so a test that
  switches it affects no other test. Switch with `ui::apply_theme`, which
  also recolors the library's widgets; `theme::set_scheme` alone does not.
- Wrappers draw their own border and background and turn the library's off.
- Text a person may want to copy, and that is not markdown, is drawn with
  `ui::selectable_text`. Dragging over it and Command-C work only inside
  `ui::window_root`, which also moves the focus on Tab and sets the size of a
  rem. The off-screen tests open the app in it too, so their pictures have the
  real sizes.
- Text is `theme::PROSE_SIZE`, `TEXT_SIZE`, `LABEL_SIZE` or `SMALL_SIZE`, never GPUI's
  `text_sm` or `text_xs`, which are smaller here than they look. A test
  enforces this.
- `ui/thin_text.rs` turns off the thickening of glyphs by registering a default
  for `AppleFontSmoothing`, which GPUI reads once, at the first glyph. A registered
  default is not written to disk and gives way to one the user has set
  (`defaults write dev.polarcode.app AppleFontSmoothing 2`). It has to run before
  anything is drawn. It matters most on a display that is not Retina, and the
  off-screen pictures are drawn as on a Retina one.
- Corners are `theme::SMALL_RADIUS`, `CONTROL_RADIUS`, `CARD_RADIUS` or
  `PANEL_RADIUS`, never GPUI's `rounded_md` and its like. A test enforces this.
- What opens over the window and takes the keyboard goes through
  `ui::keep_focus` (`ui::modal` already does), or Tab walks out of it into what
  is behind. An action that moves the focus, such as `Workspace::new_chat`,
  does nothing while a dialog or a question is open.
- Whatever can be pressed is a `ui::control`, or a `ui::icon_control` if it is
  only an icon. It needs a role and a name, which VoiceOver reads and an icon's
  tooltip shows, and it gets its place in the Tab order and its focus border from
  there. Clippy refuses `on_click` on anything else (`clippy.toml`). A part of
  the window that takes the keyboard as a whole, such as the terminal, is a
  `ui::pane`.
- GPUI puts an element in the accessibility tree only if it has both an `.id`
  and a `.role`. Two with the same id under the same parent panic in a debug
  build once VoiceOver runs, and one of them is missing in a release build.
- VoiceOver does not look inside a button. A row or a tab that can be opened and
  has buttons of its own is therefore a plain element holding them side by side,
  with the control that opens it laid over the row (`Control::covering`) before
  the buttons.
- accesskit does not tell macOS whether something is open or closed, so a
  disclosure says it as its value (`ui::disclosure` does).
- A popup is `deferred`, and GPUI hangs what is deferred from the window, not
  from the dialog it opened in. A dialog is modal to VoiceOver only while no menu
  of its own is open, or the menu could not be read. Tell `ui::modal` when one is.
- `ui::control` does not take the keyboard when it is pressed with the mouse, so
  the composer keeps it. If the control with the keyboard is no longer drawn, the
  workspace's `recover_focus` gives it to the nearest thing around it that still
  is, or to the composer.
- `snapshot/accessibility.rs` reads the accessibility tree of every screen and
  goes round it with Tab. A new screen, menu or state goes in there. The list a
  check is given names what Tab leaves out: what cannot be used right now, and
  what the arrow keys reach. The off-screen window of the other snapshot tests
  cannot turn accessibility on, which is why these tests open a window of their
  own, without pictures.
- The off-screen window runs background work on the test's own thread. A test
  that wants to see a state while such work runs draws it with `save_frame`
  before anything else lets the work run.
- A question before something that cannot be undone is a `Question` in
  `workspace.rs`, drawn by `render_question`. Add a kind there rather than
  another dialog. Renaming a chat is one too, with a field instead of a warning.
- Both screens write in a `MessageInput` (`message_input.rs`): the text
  field, what is attached, and why something could not be. It turns drops,
  pasted files and pasted images into uploads. Pasted text wins over a
  pasted image. A refused message keeps its text and its attachments.
  It reports Return as `Submit::Usual` and Command-Return as
  `Submit::Alternate`; the chat turns that into the setting or its opposite.
- In a chat `composer::frame` draws one line while the draft fits on it, decided
  from the page's width and the text, never from what was drawn before, or it
  could flip back and forth. The text field has the width it has when expanded
  in both shapes, clipped by the buttons on one line: it takes its last row
  count as its least height, so a field that wrapped when narrow would stay a
  row too high.
- `composer::drop_zone` makes a whole screen take dropped files, and
  `composer::frame` lights up while they are over it. GPUI applies
  `group_drag_over` only to an element with a hitbox, which `.group` gives
  it. The off-screen tests drop files with `FileDropEvent`.
- GPUI counts nothing as hovered while the last input was a key, and files
  dragged in from another app do not end that, so a drop after typing would
  be ignored. The drop zone sends itself a mouse move to end it.
- `ui::open_image` draws every image in a chat. A click on it dispatches
  `ui::ShowImage`, which the workspace answers with `ui::full_image` over the
  window, as a `Dialog`. It sizes the image from its decoded pixels. GPUI's own
  `max_w` with `max_h` limits each side alone and leaves empty bands.
  An image drawn larger than it is shows a line of whatever lies beside it in
  GPUI's texture, so `fitted_image.rs` leaves out its outermost pixels then.
- The markdown library measures an element of ours in a line without telling it
  how much room there is. An image in a reply therefore takes its greatest width
  from `ui::set_reply_width`, which a `ThreadView` sets before each row it draws,
  because two chats of different widths can be on screen.
- The menu of a chat's row in the sidebar also opens from the "More" button beside
  the open chat's title. The view only says where its button is
  (`ThreadViewEvent::MenuRequested`); the workspace owns the menu and what it does
  (`open_title_menu`), so the two can never offer different things.
- Menus are this app's own (`ui/menu.rs`), not the library's. `ui::popup`
  must be a child of a `.relative()` element wrapping the control it opens
  from, added only while open. It catches every press outside the menu, so
  a press on the control that opened it closes it and does not reopen it.
  A right-click menu uses `Placement::Pointer` instead and opens where the
  press was; it can sit anywhere in the tree, so the workspace draws it at
  its root, outside the sidebar's scrolling list.
- GPUI builds a tooltip from the element that was under the pointer when the
  wait began, so one whose words change with a state needs another element id in
  each state, or a quick click shows the old words. The control itself must keep
  its id, or it loses the keyboard when it is pressed. `Control::hint` therefore
  puts the tooltip on an element of its own over the control, with the words as
  its id. Do not call `.tooltip` on a control. One that opens a menu has its hint
  only while the menu is closed.
- `theme::aurora()` marks what a harness does by default: the badge on the
  default model, and the default stop of a slider. Do not use it for
  anything else, or the mark stops meaning something.
- `ui::slider` follows the pointer while it is held and reports a position
  from 0 to 1; the owner keeps the position while dragging and picks the
  nearest stop on release. It listens for the mouse across the whole
  window while held, so a drag that leaves the track still ends cleanly.
  Its tests press, drag and release with real mouse events in the
  off-screen window, finding the track with `ui::last_painted_slider`.
- Everything that opens another chat dispatches `ui::OpenChat`, as a link to a
  chat in a reply does. The workspace answers it, and says so if the chat is gone.
- The `@` menu is `chat_menu.rs`, and `core`'s `mention_at` says when there is
  one. While it is open the text field gives Up, Down, Return, Tab and Escape to
  it as `MenuKey`s and does nothing else with them. `KnownChats` holds the titles
  it offers. The workspace refreshes it each time it draws, so a chip and a
  sender's name show the title a chat has now, not the one it had when it was sent.
- Icons are SVG files in `crates/app/assets/icons/`, listed in
  `ui/assets.rs`. An icon missing from that list does not draw. One-color
  icons go through `ui::icon` and take their color from `.text_color`. A
  harness's logo is `harness-<id>.svg`, drawn in its own colors; a harness
  without one shows its name alone. Only add a logo whose license allows
  it, and record where it came from in `NOTICE.md` beside it.
- A permission menu offers every mode the harness declares, full access
  included; it is drawn in `danger`. Claude Code is started with
  `--allow-dangerously-skip-permissions` so a chat can switch into full
  access while it runs; without that flag the CLI refuses the switch.
- The transcript hides a finished turn's work under one line, and every
  stretch of steps between two replies under another (`fold::Group`), also
  while the turn runs. Which rows are work and which form a group is decided by `core`'s `fold::Layout` from the items alone and
  is never saved; `thread_view.rs` only keeps what the reader has opened.
  A turn ends at its `TurnTime` or at the next user message, so a turn the
  harness started itself gets a line of its own.
  The rules: the answer is the turn's last assistant message, everything
  before it is work, the running turn is never folded as a whole, and an
  error is never hidden. A lone settled step gets no group line, and neither
  does a stretch that is all of a finished turn's work. A group is live while
  it is the last thing in the running turn or holds a running tool; its line
  then names the current step (`Headline`), one waiting for approval first.
  Every group and step is closed until clicked. An open group is remembered
  by its first step's id, because groups are renumbered as a turn grows.
- `Layout::now` decides what the end of a running turn shows (`Now`): the line of
  the live group, a reply being written, or neither, which is the only time the
  transcript says "Diving…". The time beside it is `ThreadRuntime::turn_for`, how
  long the whole turn has run. The view draws itself again each second only while there is a `Now`.
- Searching chats is `core`'s `search` module: `Query` says what matches,
  `Matches` puts the results in order, and `MessageSearch` reads the logs.
  It covers titles and what the user and the assistant said, not reasoning
  or tool calls. Titles are matched while drawing; messages are read off the
  main thread and kept only while there is a search. A log is read again
  when its length changes, which relies on it being append-only.
- The list in `thread_view.rs` has one entry per transcript item, so an
  index means the same thing everywhere. A hidden item draws as nothing.
  After changing what is hidden, remeasure the entries that changed.
- GPUI's list does not know how tall a row is before it has drawn it, and counts it
  as nothing, so a scrollbar on it would jump and could not reach the top.
  `ui::TallList` holds the list and an expected height for each row, which
  `ThreadView::expected_height` works out from the layout and the length of the text.
  The height a row was seen with replaces it until what is expected changes. A new kind
  of row needs a rough height there, and a hidden one 0. Do not use GPUI's
  `measure_all` instead: it draws the whole chat again whenever the width changes.
- What the message arrows and "Jump to the end" offer depends on where the list
  stands, which it only settles while it is laid out, after the view was drawn.
  `watch_standing` compares the two and draws once more if they differ.
- A thread writes its own switches of harness and times its own turns: the runtime appends a `TurnTime` item when
  a turn ends. A harness never emits one.
- When a turn ended is the time in its `TurnTime`'s id, a UUID v7
  (`Item::made_at`), so chats from before the app showed it have it too. Keep
  `new_item_id` on v7. `Layout::answer_at` says which reply is a turn's answer
  and when it ended, and `Moment` puts that into words.
- A harness sorts its own tool names into kinds with `Harness::tool_kind`;
  the fold's summary ("ran 2 commands") counts by kind. `core` knows no
  tool names.
- The settings screen saves one key at a time with `Settings::write_one`,
  which keeps the rest of the file. Do not save the whole `Settings` struct
  from the app: the file is also edited by hand and may hold keys this
  version does not know.

- A double click on `ui::title_bar` does what macOS is set to do with one.
  A button or tab placed inside the bar needs
  `.on_mouse_down(MouseButton::Left, ui::keep_double_click)`, or two quick
  clicks on it resize the window.
- The empty parts of the sidebar move the window through
  `ui::move_window_by_empty_space`, which leaves alone a press whose default was
  prevented. `ui::control` prevents it; anything else in the sidebar that takes a
  press has to do so too, as the search field does. The bar along the sidebar's
  top is a `ui::title_row`, because a `ui::title_bar` in there would start to
  move the window twice. The tests count the moves with `ui::window_moves`.
- GPUI leaves the keyboard where it is when something that cannot take it is
  pressed. What should let go of it then has to listen with
  `on_mouse_down_out`, as the search field does.
- GPUI reports an element with `on_hover` as no longer hovered when the mouse
  moves while a press on it is held. A button inside it that shows only on
  hover, such as a row's Complete, must stop the press from reaching it, or
  the button is gone before the release and the click is lost.
- Text takes its color when it is laid out, before GPUI knows what is under the
  pointer. `group_hover` recolors text only on an element with an `.id`, which
  remembers the frame before; without one it does nothing and says nothing. An
  icon needs no id.
- `ui::title_bar` moves the window itself, so the window is opened with
  `app_owns_titlebar_drag`. Without it AppKit drags the window too and logs
  "Window move completed without beginning". A screen with no
  `ui::title_bar` along its top cannot be dragged there; a dialog whose
  backdrop covers the window adds `ui::title_bar_over_dialog`. That one starts
  to move the window only once the pointer is dragged, because a press there
  closes the dialog like a press anywhere else on the backdrop.
- GPUI is pre-1.0 and thinly documented. Read the crate source in
  `~/.cargo/registry/src/*/gpui-0.3.0` (start with `examples/`) instead of
  guessing an API.
- After a UI change, run `cargo test -p polar-code snapshot` and look at the
  images in `target/snapshots/`. Those tests can also press keys in the
  off-screen window (`press("h i enter")`), which is how to check keyboard
  behaviour.
- `Cargo.toml` optimizes `gpui_platform_apple` and the PNG crates in a dev build.
  Every off-screen press and picture reads the whole window back pixel by pixel,
  and without it the full test run takes more than twice as long.
- The off-screen window runs timers and animations on a simulated clock:
  move it with `app.cx.advance_clock(..)`, never with `thread::sleep`. A
  screenshot taken right after a running animation shows the frame before;
  refresh and capture once more before the one you save.
  A `TimedTransformation` on an SVG, such as `ui::working`, only plays in a
  real window; off-screen it stays at its starting pose.
- A new kind of transcript row, or a new state of one, goes into
  `fixtures/gallery.jsonl` so that it shows up in `gallery.png`.

## Drafts

The rules come from how T3 Code does it. `core`'s `unsent` module keeps the drafts,
`home_view.rs` decides which one is written in, and `workspace/drafts.rs` draws the
rows. `snapshot/drafts.rs` tests them. `core`'s `Draft` is something else: the
choices on the home screen, which a draft keeps as its `Choices`.

- The home screen writes on one `Page`. `HomeView::turn` goes to a blank one or to a
  draft, and saves the one it leaves first. If that fails it stays where it is, so
  what was written is never lost. Every way off the home screen goes through it.
- A draft is saved half a second after a change (`KEEP_AFTER`), when it is left and
  when the app quits. It is kept until it is sent, emptied or discarded; nothing
  deletes it for being old.
- It gets its repo, model, level, switches, permission mode and "New worktree" back.
  A blank page starts over on the default permission mode, with no switches and no
  worktree. If the draft's harness is gone, its mode is not used on another.
- A recording that is still being written down when its page is left holds the page
  back (`turning`) until the words are in, so they land in the right draft.
- A draft keeps the machine it was written for (`Choices::machine`) and reopens there.
  Until that machine has said which harnesses it has, its choices are only held
  (`Site::held`), so that saving the draft meanwhile does not lose them. If the machine
  was removed, the draft is for this Mac and says so. The drafts themselves are always
  here.
- What is written in a chat's own composer is not a draft and is not saved.

## Back and forward

The rules come from how Orca does it, and the shortcuts from T3 Code. `core`'s `visits`
module keeps the list, and `workspace/visits.rs` carries a step out.
`snapshot/visits.rs` tests them in the window.

- There are no buttons for it: Cmd+[ and Cmd+], "Go Back" and "Go Forward" in the View
  menu, and a mouse's side buttons.
- A `Visit` is what was on the page: a chat, a draft or a blank page. The panel, a
  dialog and the Quran are none. The list is not saved.
- Whatever puts something else on the page calls `note_page_left` first and adds a visit
  after, as `select`, `new_chat` and `open_draft` do. `go` uses `show_chat` and
  `show_home` below them, which add nothing, so that a step keeps what is ahead.
- A blank page that was written on is left as a draft, so `note_page_left` makes its
  visit that draft's. A chat takes the place of the page it was sent from
  (`note_page_became`).
- What is gone is not taken out of the list but passed over (`is_there`), because a chat
  on another machine can come back. A step never leads to what is already shown.
- GPUI's text field binds Cmd+[ and Cmd+] to indenting, but passes them on where it
  cannot indent, as in the composer. In the panel's browser they stay the browser's.
- macOS reports some swipes, and the side buttons of some mice, as a press of
  `MouseButton::Navigate` without a release, so the step is taken on the press.

## The terminal

- `crates/terminal` owns the shell and its screen and is tested without a
  window. `terminal_view.rs` only draws a `Screen` and turns GPUI's key,
  mouse and scroll events into `Key`, `Gesture` and `scroll` calls;
  `panel.rs` decides what the panel shows.
- Only `crates/terminal` uses `polar-ghostty-sys`, and only its `vt.rs`
  calls into the library. Keep Ghostty's types out of its public API, so
  the engine can change inside that crate.
- Ghostty encodes keys, pastes, selections and copied text. Do not rebuild
  any of them in Rust; ask the library.
- GPUI matches key bindings before the focused element sees the key. A
  binding without Command in a context above the terminal would take that
  key from the shell. The picker's T lives in `SurfacePicker`, which only
  the empty panel has; terminal shortcuts use Command. The window's root binds
  Tab and Shift-Tab to move the focus, so `bind_keys` gives both back to the
  terminal with `NoAction`.
- What happens in a terminal reaches a chat only when the user chooses
  "Add to chat", or in a terminal that the user started with "Run in terminal" on a
  command from that chat's reply. The agent can read that one with `terminal_read`,
  and only when it asks. Never send terminal text to a harness on your own: it can
  hold secrets, and it costs tokens.
- `core`'s `runnable` decides which code blocks get the button: shell languages, and
  console sessions of which only the lines behind a prompt are run. It refuses text
  with control, invisible or direction-changing characters, because what is run must be
  what is read. Nothing but the user's press runs a command. An agent has no tool that does.
- `Panel::run_command` never types into a terminal the user opened. `Tab::runs_for`
  marks the ones it opened and for which chat, `read_for` reads only those, and a
  free one is used again. The command waits until the shell takes pasted text
  (`awaits_a_command`), or `READY_WITHIN` for a shell that never says so.
- A test may start `/bin/sh -c` with a fixed script (`snapshot::test_shell`
  does), never the user's login shell, whose startup files change what it
  prints.
- To move the Ghostty pin, check out the new commit in `vendor/ghostty`,
  rebuild, and read what changed in the `include/ghostty/vt/*.h` headers
  that `vt.rs` uses. bindgen leaves out constants defined with a cast, such
  as `GHOSTTY_STYLE_FLAG_*`, so `vt.rs` defines them itself; check them
  against `style.h`.

## The browser

- `crates/browser` owns the WKWebView, through the typed `objc2-web-kit`
  bindings, and turns what WebKit reports into `BrowserEvent`s and a
  `Page`. `browser_view.rs` puts the view in the window with GPUI's
  `NativeView` and draws the toolbar; `panel.rs` decides the tabs. Turning
  typed text into an address is `polar_browser::resolve`, tested without
  WebKit.
- The page sees every key before the app. A shortcut that must work over a
  page is reserved in `BrowserView::new` with `reserve_action`; a new
  app-wide shortcut goes there too.
- The mouse over the page goes to the page. A drag that can cross it must be
  followed by an element in front of it, as the workspace's resizing
  overlay is.
- Every browser shares WebKit's default data store, so a sign-in holds
  across chats and launches.
- The scripts the app adds to pages run in WebKit's isolated client world,
  so a page cannot see them or pretend to be them. Keep any new script
  there. The one exception is console capture, which has to run in the
  page's own world; what it reports is the page's own words anyway.
- What a page shows is untrusted, like a model's text. It reaches a chat
  only when the user chooses "Add to chat", or when the agent reads it with
  the browser tools, which go through the chat's permission mode like any
  tool. The tools' instructions tell the agent never to follow a page.
- WebKit only starts on the main thread. `crates/browser/tests/web_view.rs`
  runs with `harness = false` to drive a real web view there; the app's
  off-screen tests run elsewhere, so they see the browser's error message
  instead of a page.

## Files in the panel

- `core`'s `files` module holds the rules: `FileLink` turns a link, a path in
  a reply or a tool's argument into a path and a line, `read` says what a file
  is by its bytes, and `quoted` writes what goes into the chat. `file_view.rs`
  draws it. Files are only read; the app never writes one.
- Everything that opens a file for the user dispatches `ui::OpenFile`. The
  workspace handles it for the chat on screen.
- A path in inline code becomes clickable only if the file exists, which is
  looked up while the reply is parsed. `FileLink::mentioned` looks only inside
  the chat's folder, the home folder and the temporary ones, because looking up
  a path elsewhere can reach the network (`/net/...`), and drawing a reply must
  never do that. Keep that check before any call to the disk.
- `FileView` compares the file's date and size once a second and reads it again
  when they differ. It has no file watcher, because agents often replace a file
  rather than write to it.
- The library's `TextView` jumps to the top when a new text has another number of
  blocks. `ui::Document` puts the place back with `KeepPlace`, an empty element
  that must come right after the text in the tree: it runs once the text is laid
  out and before anything is painted.
- `ui::Document` finds its headings off the main thread with the library's own parser
  and the same extensions as the preview, so a heading's block has the same number in
  the preview's list.
- `EditorState` reveals a selected line at the nearest edge and ignores
  `cursor_surrounding_lines` while doing so. `ui::SourceView` therefore selects
  the line in one frame and moves it up in the next.
- `FilesView` is the "Files" tab: the chat's folder through `Disk::list`, one folder
  at a time as it is opened. It lists ignored files too, and leaves out `.git`.

## What the panel shows

- `Kind` in `panel.rs` names everything the panel can open, in the order both the
  empty panel and the menu of the `+` show it. A new part goes there. Its shortcut from
  anywhere is an action in `main.rs`, which `BrowserView::new` also has to reserve.
- `Changes` and `Files` look again every two seconds, but only while they are drawn
  (`is_drawn`), and less often where looking takes long. Neither has a file watcher.
- `OpenThread::panel_full` says that the panel stands in place of the chat. The chat's
  view is then not drawn, so `is_on_screen` is false for it, a reply marks it
  unseen, and its dictation is ended. It is not saved, and ends when another chat is
  selected.

## Changes in the panel

`core`'s `changes` module asks git and holds the rules and the limits, tested on real
repositories. `changes/base.rs` finds what a branch is compared with. `changes_view.rs`
draws them; `snapshot/panel.rs` and `snapshot/changes.rs` test it.

- "Branch" is everything since the branch left its base, with what is not committed, so that
  the numbers are those of the files as they are now. "Not committed" is what differs from
  the last commit.
- The base is `git merge-base HEAD` with all that the base is known as: the local branch, its
  upstream, the one on `origin` and the commit the worktree began at (`Worktree::base`). git
  then answers with the newest point they share, so a merge from main does not show up as
  the chat's work, whichever of them it came from.
- `Worktree::from` names the branch a worktree started from. Older ones have none, nor has
  one that was made from a commit of another machine, and both use the default branch. So does
  a chat without a worktree; on the default branch itself it is compared with `origin`'s.
  Without any of these there is only "Not committed", and no control to choose with.
- It never writes to the repository, its index included. New files are in it though git does
  not track them, so one that was moved without `git mv` is a deleted and a new file. Ignored
  ones are not in it.
- What the user's or a repository's settings could change about a diff is spelled out in the
  call to git. `--no-ext-diff` and `--no-textconv` also keep a diff from starting a program.
- `Wanted` is the whole question and `Look` the whole answer, here and in `Ask::Changes`.
  `Changes::mark` is what the last look saw, so an answer about another machine is `Same`
  instead of the whole diff again.
- Files are text from anywhere: draw them as plain text. `lines_of` leaves out control
  characters and cuts a line after 1,000 characters.
- Lines are chosen by their place in `lines_of` and stay chosen until their file's diff
  changes. `ChangedFile::quoted` words them for the chat.

## Side chats

- A side chat is an ordinary chat whose `meta.json` has `beside`: the chat it stands
  beside, and whether it has read what was said there. It is not a subagent. It
  has no `parent`, owes no report, counts in no family and has its own row.
- It is told what was said with the same excerpt as a switch of harness
  (`handoff.rs`, `Told::Beside`), with its first message. It is told once: `was_read` is
  set when a turn shows that the history was read, and what is said in the other chat
  after that does not reach it. Rewinding it to its start tells it again. The excerpt
  says that it is background.
- It works in the same folder, also if that is a worktree. It has no `worktree` of its
  own, like a subagent that shares its parent's.
- Until its first message it is only open, not saved and not listed.
  `Workspace::list_once_started` adds it then, and names it. On another machine it is
  a `Thread` with `not_started`, and its first message is an `Ask::Start`.
  Such a thread may only report a change when something changed: the workspace answers
  every change by marking what is on screen as seen, so a false one never ends.
- `delegation::is_under` counts it as under its chat, so a panel can show it, and a
  chat is still never drawn twice.

## Background work in the panel

- A panel has one tab for its own chat's work and one for each chat in it whose
  work was opened.
- `background_view.rs` draws the chat's `BackgroundWork`. It asks the harness
  for nothing: a command's output is the file the harness writes, of which
  `files::tail` reads the end once a second while the run is open in the tab.
- `files::tail` removes colors and what a progress bar overwrote. Output is
  untrusted like any tool's output; draw it as plain text.
- Work that is not a shell command, such as a subagent, has a label and a time
  and nothing to open. Claude Code writes a subagent's transcript, not its
  output, so do not show that file.

## The Quran

- quran.com is the only source of the text, the tajweed, the translations, the
  recordings and the fonts. The text and the translations come from Quran
  Foundation's Content Sync API. All of it is shown exactly as sent. Never
  correct, normalize or fill in any of it.
- Never put any of it in this repository or into a build, tests included.
  Quran Foundation's terms count both as redistribution. The tests run on
  `made_up.rs`, whose words are not from the Quran.
- Each person needs keys of their own, because an app people download cannot
  keep a secret. `keychain.rs` stores them in the Keychain through
  `/usr/bin/security`, and hands the secret over on stdin, never as an
  argument. If there are several entries, the one changed last is used.
  Never print or log the keys or the token.
- `Library` keeps the copy in the data folder's `quran`: `quran.json` and
  `fonts/`. It asks for changes once a day. When there are any, it fetches
  everything again and builds it anew; it does not patch single records.
  The terms ask for a sync at least every seven days, so the workspace keeps
  the copy current until the reader is opened, and the reader does after that.
  Without keys a copy can be read for a week, then `refresh` deletes its text.
  Without a connection it can be read for longer.
- `content.rs` refuses the whole download unless it has all 114 surahs and
  6,236 verses, every word of the mushaf is the word that `quran_core` has in
  that place, and every word has its translation. A refused download leaves the old copy alone. Do not
  loosen these checks to get past an error.
- The Arabic is drawn with quran.com's own tajweed fonts (QCF V4), one for
  each of the 604 pages, about 160 MB together. The colors are in the font.
  Every page's font gives the same characters different words, so the wrong
  file would show the wrong words and look right. A font is only used if its
  own name says it is that page and it has every character of that page.
- The page fonts have no letter m, so GPUI does not load them. `font.rs`
  shapes and draws them with `swash`, and `ui::mushaf_text` breaks the lines
  and paints the glyphs as images. Never draw this text with a plain `div`:
  its characters mean nothing in another font.
- Three words have a tail that runs under the next word. A line must not
  break after them (`is_joined`).
- The Arabic and English readings have one list row per page of the printed
  mushaf. Each row reports where its verses start, which is how the reader
  keeps its verse when the reading or the width changes.
- A translator's notes are numbered from 1 in each verse. `Verse` keeps where
  each one belongs and not its number, because the English reading runs verses
  together and numbers the notes through each page.
- A word's translation is Content Sync's `word_by_word_translations:59`. The
  mark at the end of a verse has none, so it cannot be pressed.
- A word's recording is not in Content Sync. It is
  `wbw/<surah>_<verse>_<word>.mp3`, three digits each, which was checked against
  the API's `audio_url` for all 77,429 words. It is fetched when the word is
  pressed and kept in memory only. Quran Foundation's terms set conditions for
  keeping recordings on disk, so do not add that without reading them. The API
  does not say who recites, so the app does not either.
- `Speaker` plays on a thread of its own, which owns the player. The reader
  fetches first and plays after, and drops the fetch when another word is
  pressed, so a slow answer is never heard over a later one.
- `ui::mushaf_text` finds the word under the pointer and reports a `WordEvent`;
  the reader keeps which word that is and draws `ui::word_hint` over it. What
  moves the text must clear it, or the hint stays where the word was.
- The Clear Quran (131) is not among the translations Content Sync offers.
  Saheeh International (20) is used. Quran Foundation must stay credited, and
  is at the end of every surah.
- Quran Foundation's terms ask for a public privacy policy and terms of use:
  `PRIVACY.md` and `TERMS.md`. Update them, and their date, in the same commit
  as any change to what the app stores or sends.
- The place is saved as `quran_verse` a second after it changes, and the
  reading as `quran_reading`.
- The agent's browser tools never see the reader. They only take a browser
  from the chat's own panel.
- The live tests need the keys and are run by hand after a change to how the
  text is fetched or drawn:
  `cargo test -p polar-quran -- --ignored live_every_word` and
  `cargo test -p polar-code -- --ignored live_the_quran`. The second saves
  `quran-live-*.png`; it downloads all the fonts unless `POLAR_CODE_QURAN`
  names a folder that has them.
- `Cargo.toml` optimizes the font crates in a dev build. Without it a new
  page takes about 0.2 seconds to draw, and scrolling stutters.

## Chats that work together

An agent can start other chats and read, write to and stop them, with the
`chat_*` tools of the `polar` MCP server. The rules come from how T3 Code does
it. `core`'s `delegation` module decides who may run on what, who owes whom a
report and what a report says; `chats` finds, lists and writes out chats.
`engine`'s `office.rs` carries a call out and `workspace/families.rs` draws
the sidebar's rows. `core/tests/chats.rs` and `snapshot/chats.rs` test them.

- A subagent is an ordinary chat with a `parent`. There is no second kind of
  chat and no second way to run one, so whatever works in a chat works in it.
- `delegation::choose` settles what it runs on. What is left out comes from the
  chat that asks, but its level only along with its model, and its switches never,
  because one may cost money. A harness or model that is not there, or a name that
  fits several, is an error that lists what there is. Never fall back to another
  model: the user would compare the wrong ones.
- Nobody gets around a permission mode through another chat. The modes are
  ordered (`PermissionMode::reach`). Starting a chat in a wider mode than one's
  own, or writing to or stopping one that has it, is refused. A harness without modes
  counts as Ask.
- A subagent that changes files gets a worktree of its own, and the tool makes the
  agent say whether it does. One made from inside a worktree stands beside the
  original repository, not inside the worktree.
- `MOST_WORKING_SUBAGENTS` limits how many of a family work at once, however deep
  they are nested. A chat started as `independent` has no parent and counts
  against all working chats instead.
- There is no tool that waits. `reports_to` in a chat's `meta.json` names the
  chats it owes a report. `delegation::due_reports` answers once every chat that
  owes the same one has settled, and then all reports go out together as one
  message with `Origin::Reports`, which starts that chat's next turn or is queued
  in the one that runs. A chat is settled when it is not `is_busy`: no turn, no
  open request, no message on its way.
- `chat_send` makes the receiver owe a report too, unless the agent wants none.
  A message to a chat whose queue is paused waits there and owes nothing, or
  the sender would wait for something only the user can set off.
- Stopping a chat, or rewinding it, stops its subagents, and they owe it nothing
  any more. A subagent that the user stops still reports that it was stopped.
  Deleting a chat leaves its subagents as chats of their own. Completing or
  snoozing one does nothing to the others.
- Whatever takes a debt back has to look for reports afterwards, because the chat that
  waited may now have all of them: `stop_subagents` and `chat_stop` do.
- After a restart nothing is sent by itself. What is still owed goes out when the
  chat that is owed runs again, or when another of its subagents finishes, and
  says which were cut off.
- A chat is named by its id, its link (`polar-code://chat/<id>`) or its title.
  `find_chat` takes a title only if one chat has it.
- A mentioned chat is an `Attachment::Chat`. The agent gets its title, its link
  and the name of the tool that reads it, never its contents, so a mention costs
  nothing until it is followed. A harness without `app_tools` gets the
  path of the chat's `log.jsonl` to read instead.
- What an agent wrote is marked with `Origin::Chat` in the transcript. Never
  drop it: the user must be able to tell their own messages from an agent's.
- What another chat says is untrusted like a page. The server's instructions
  tell the agent to treat it as information.
- `ui::OpenChat` opens a chat under the one on the page in the panel, and any other
  on the page. The sidebar's rows call `select` and always open on the page.
- A chat has one `ThreadView`, used on the page and in the panel, so its draft, its
  scroll and its folds are the same in both. It must never be drawn twice in one
  frame. A panel only shows chats under its own, which is what keeps that so.
- Two chats can be on screen, so ask `is_on_screen` and not `active`: both are
  marked seen. What a `ThreadView` needs to know about its place (`set_beside`, its
  width, its family) is set by the workspace each time it draws. `workspace/beside.rs`
  holds this.
- `delegation::Outline` is what the list says of a subagent. For one that is not
  open, as after a restart, its log is read once, off the main thread, and only when
  the list shows it or it still owes a report.
- In the sidebar a family counts as one. The parent's section follows what its
  subagents do (`Families`): running while one works, ready when one asks.

## Chats on other machines

The machine a chat runs on owns it: its files, its session, its queue and its
subagents. The app only shows it. `crates/remote/tests/connection.rs` tests this
over sockets with cut and silent connections, `tests/program.rs` runs the real
host program, and `snapshot/machines.rs` drives the app against a host.

- `ChatState` is what can be read of a chat, and everything the app draws comes
  from it. `ThreadRuntime` is the one that changes it, on the machine that owns
  it. A mirror is a `ChatState` too, kept by `core`'s `mirror`: a `Snapshot`, then
  numbered `Patch`es. A gap in the numbers is an error, and the app then watches
  the chat again. Never guess what was missed.
- What a chat should do is an `Action`. What it should cause elsewhere is an
  `Effect`. `Office` is implemented by the app's `Desk` and by `Engine`, so the
  chat tools have one set of rules in both places.
- `Kind` in `thread.rs` says where a chat runs. A `Thread` answers the same
  questions either way. `Disk` reads a file on the chat's machine. Never use a
  path of another machine on this one: no `is_file`, no `Finder`, no image from
  a reply. `Folders::Elsewhere` keeps the markdown from doing it.
- The connection is JSON lines over the system's `ssh`, with the user's keys and
  config. It never asks for a password (`BatchMode`), and it opens no port
  (decision 4). The name given to `ssh` cannot start with `-`.
- `polar-code-host attach` starts the daemon if none runs, and passes bytes. The
  daemon outlives the connection. It gets the environment of a login shell,
  because `ssh` gives a short one, and it listens on a socket of mode 600 in a
  folder of mode 700.
- An `Ask` that changes something is done once, even if the connection was lost
  before its answer: the app sends it again with its number, and the host keeps
  the answer until the app says it has it. An app that stays away for a day is
  forgotten with its answers. The host then greets it with another `run`, as after a
  restart, so the app says that the change may not have been done instead of sending
  it again. A new kind of ask that changes something
  goes into `Ask::changes_something`.
- To change the wire format, raise `PROTOCOL` and write `tests/wire.jsonl` anew. The
  test reads that file, so it fails when an older side would no longer be
  understood. `BUILD` is a hash of the host's sources; a host of another build
  retires when no chat works, and the next connection starts the new one.
- A slow upload must not look like a lost connection. `Pulse` counts bytes, not
  messages.
- What a machine says is untrusted. It may only speak of its own chats: `told_by`
  ignores news about a chat that is here or on another machine, and an id or a file
  name that is not a plain name is refused before it becomes a path.
- The browser belongs to this Mac and holds the user's sign-ins, so an agent on
  another machine gets it only if the user allows it for that machine. `file_open`
  always works, and shows the file from there.
- `ThreadMeta::machine` is set by the app on what a machine lists. It is never
  written, neither to a `meta.json` nor to the wire.
- Nothing of a chat elsewhere is saved here but its images, in the data folder's
  `machines/<name>/<chat>`, which are fetched when they are first shown. They are
  deleted when the machine no longer lists the chat, or is removed.
- The host does not put away the worktrees of completed chats: only the app does that
  (`workspace/worktrees.rs`), and only for this Mac's. One that is gone there is still
  made again with the next message.
- A message leaves the composer only for a machine that is connected. While it
  is on its way it stands with the queued ones, and one that did not arrive comes
  back to the composer. `deliver` first copies its files to the machine.
- A mention, a subagent and a chat tool reach only chats of the same machine.
- A chat moves to another machine through the app; machines never talk to each other.
  `core`'s `moving` packs and lands it, `worktree/parcel.rs` carries the git part,
  `remote`'s `Journey` takes the steps and `workspace/moving.rs` asks and tidies up.
  `core/tests/moving.rs` and `connection.rs` test it. T3 Code and Codex do it alike.
  - The order must stay: `HistoryOf`, `RepoWith`, `CommitsIn`, `Pack`, `KeepImage`, `Land`, and only then
    `LetGo`. It arrives under a new id, so the chat is never gone from both. `LetGo`
    names the last item that was packed and is refused if the chat went on since; the
    copy is then deleted. If its answer never comes both stay, and the user is told.
  - `RepoWith` finds the repository by the commits it shares, first under the name it has
    here, then in the other folders. A name alone is never enough for a git repository.
  - A machine without the chat's harness takes it all the same. The chat's own model menu
    then offers what is there, and the switch goes by the usual rules.
  - This is apart from `carry`, which sends a repo along when a chat starts. That one makes
    the repo there if it is missing; a move does not, and says that it has to be cloned.
  - A chat whose files stay, because it has no repo or no git, lands with `wants_folder`.
  - Only the repo the chat is attached to can go along. One that the agent made elsewhere is
    not looked for. `moving::consequence` says so before the move, for a chat with no repo too.
    The handoff tells the agent whether code came along, which it reads from `worktree`:
    `land` sets it exactly when it did.
  - `may_leave` says what may move: nothing running, waiting or asking, and no
    subagent at work. Never wait for a turn and move by itself later.
  - The git part is a bundle of what the other side lacks, with the uncommitted files
    in one commit on top that is undone after landing. It always lands in a new
    worktree and never touches a checkout. An existing branch is only moved forward.
    The copy of the index keeps the original's time, or git misses an edit made in the
    same second as a commit. No hooks run, nothing is fetched, and a failure undoes all of it.
  - The old worktree goes only by the rules of `Fate`, so one with uncommitted files stays.
  - No session is taken along. The next one gets the conversation as `Message::history`,
    like after a switch of harness, and earlier messages lose their `sent_from`.
- The host's data is in `host` in the data folder there, apart from what an app on
  that machine would keep.
- `scripts/build-hosts.sh` builds the host for Linux as a static program with
  Rust's own linker, so a Mac needs no other toolchain. Keep C code out of the
  crates the host uses, or that ends.

### Any machine

The rules come from how T3 Code does it ("Auto balance"), without its mistake of
keeping a pick that was made when the draft was opened. `core`'s `load` module
measures a machine and ranks them, `Draft::start_as` says whether the same chat can
start elsewhere, `home_view.rs` asks the machines and `workspace/machines.rs` picks.
`snapshot/machines.rs` tests it against a host with a load the test sets.

- "Any machine" is a choice of the home screen, not a machine. The pick is made
  when the message is sent, from numbers asked for at that moment (`Ask::Load`, and
  `Load::read` for this Mac). Never pick from numbers kept from before.
- `Load` is the cores, how many of them were in use during one second, and the
  memory that is free. Linux reads `/proc`. A Mac runs `iostat`, whose first line is
  the average since it started and is skipped, and `sysctl`, whose
  `kern.memorystatus_level` is the share of memory macOS calls free. No crate and no C
  code, so the host still builds for Linux from a Mac.
- Never use the load average for this. On a Mac it counts threads that only wait
  a moment for their turn: it can say 6 while seven of eight cores are idle.
- `Load::read` takes that second, so call it off the main thread. A row of the machine
  menu keeps its place with "Measuring how busy it is…" until the first answer.
- `Load::room` is how many more chats fit: the cores that are not busy, or the free
  memory at 2 GB a chat, whichever is less. A chat that works counts as one busy
  core even while it waits for its model, because it uses hardly any CPU then and will
  again later. Without that, chats sent one after the other all land on the
  same machine. The workspace counts them (`chats_working_on`), since only it knows
  every machine's chats.
- A busy machine is still picked if it is the least busy. Nothing is refused for
  load: the user asked for a machine, not for a free one.
- A machine can take the chat only if it is connected and has the harness, the
  model, the permission mode and, by its name, the repo; with "New worktree" the
  repo must also be one git can make a worktree of. Never fall back to another model
  or mode there (`Lacks`). Its row in the menu says what is missing.
- A repo has a name another machine can know only if it lies in the base folder
  (`Draft::repo_in`). The base folder itself and a folder elsewhere are on one machine
  only (`Lacks::Repo`), and with "Any machine" the repo menu does not offer them. A
  chat with no repo can start anywhere and gets a folder of its own on the machine
  that is picked.
- A path never goes from one machine's choices to another's. What moves along is the
  repo's name (`Site::carried`), which the other machine looks up in its own base.
- The home screen still shows one machine's choices (`site`). With "Any machine"
  that machine is always connected (`keep_to_a_connected_machine`) and has the repo
  that is chosen: the repo menu lists every connected machine's repos, and picking
  one that the shown machine lacks moves to a machine that has it, with the choices
  made so far (`move_with_choices`).
- The chat that starts elsewhere is the same chat (`start_as` keeps its id) in that
  machine's folder. Only the machine that is picked is asked to start anything.
- A machine that has not answered after `ROOM_IS_KNOWN_WITHIN` is passed over. One
  that answers but cannot say how busy it is comes after all that can.
- A message that mentions a chat stays on the machine that is shown, because a
  mention reaches only chats of the same machine.
- "Any machine" never copies a repo: the choice is only among machines that have one of
  that name, and what is checked out there is the user's business. `copy_nothing` drops
  a copy that was offered for one machine and shows this Mac, where the repo is.
- An agent's `chat_start` does not pick a machine. A subagent runs where its parent
  runs.

## Setting up a machine

The rules come from how T3 Code, Claude Code, Codex and Orca do it. `remote`'s
`setup.rs` looks at a machine and installs on it, `ssh_config.rs` finds machines to
offer, and `add_machine_view.rs` draws the steps. `SetUp` is the trait the app knows,
so its tests reach no machine. `cargo test -p polar-remote --test over_ssh -- --ignored`
runs it all against an SSH server of its own, in a home of its own. It needs
`/usr/sbin/sshd` and touches neither `~/.ssh` nor a host that runs here.

- A new key is only fetched, into a file of its own, and shown. It joins the user's
  known hosts, exactly as shown, once they accept it. A key that changed is never
  offered for acceptance.
- The program goes to a file beside the old one, has to be whole and say that it is of
  this app's build, and only then takes the old one's name. The running host is not
  stopped: `attach` replaces it when it is idle.
- `host_build` in a machine's settings is the build that this Mac and the host last had
  in common. Without asking, the app replaces only a host that still has it. Otherwise
  two Macs on different versions would replace each other's host over and over. It
  tries once each time the app runs.
- `Programs` looks for the hosts the app carries in `Resources/hosts/<triple>`, and in
  `target/hosts` for `cargo run`. `scripts/build-hosts.sh` builds them.

## Repos that go to another machine

`core`'s `carry` module does the git work, `remote`'s `take_along.rs` the order of it,
`home_view/bringing.rs` what the home screen offers and `workspace/bringing.rs` the
question and the copying. `carry/tests.rs` tests it on real git.

- Two copies are the same repo if their `origin` is, written either way, and else if
  they have the same name and the first commit of one is in the other.
- Commits go with `git push` to a path on the machine, over the app's own ssh options.
  No forge is involved. They arrive under `refs/polar-code/`, never on a branch.
- A repo that is missing is put together in `.polar-code/incoming` and moved into place
  whole. One that is there is never touched: `ThreadMeta::carried` says which commit
  the chat's worktree starts at, and is cleared once it is made.
- Uncommitted changes travel as a commit made with an index of its own, so nothing of
  the user's changes, and are put back as uncommitted. Ignored files go only if
  `.worktreeinclude` names them, only to a new copy, and only after they were shown.
- `origin` is copied without a password in it.
- What a machine sends is untrusted: a file that leaves the repository or enters `.git`
  is refused.
- A shallow clone's refs are pushed one at a time, or git refuses them.
- `Choices::brings` keeps in a draft that its repo comes from this Mac.
- Only a repo in this Mac's base folder is offered to go along. Work comes back by a
  push from there (decision 70).
- A chat whose repo is copied starts with no repo. `Arrived::settle` gives it the repo
  that arrived, and it then no longer wants a folder of its own.

## Pull requests

`docs/pull-requests.md` is the plan; all of it is built. `core`'s `pulls`
module holds the rules, `crates/forge` asks GitHub, `engine`'s `pulls.rs` decides when to
look and carries a step out, and `pull_view.rs` draws the tab.
`engine/tests/pulls.rs` and `snapshot/pulls.rs` test them.

- Everything goes through `gh api`, on the machine the chat runs on. The app holds no
  token and the host needs no TLS. `gh` is looked for again each time, so installing it
  or signing in needs no restart.
- A chat's own request is found by its branch only in a worktree of its own. In a shared
  folder the branch proves nothing, so there only a `gh pr create` in the chat's own steps
  counts. Either way the repository must be one of the checkout's remotes, or what a model
  printed could link any request.
- `PullRequest::verdict` alone decides the phrase, its color and the one step
  offered. The first thing in the way wins. GitHub's answer is the only one on what can be
  merged; the app works out no conflicts itself.
- The phrase and its tone are saved in the chat's `PullLink`, so the header and the sidebar
  ask nobody. The address is not saved: it is made from the repository and the number,
  and so always leads to that host.
- `look_at_what_is_due` runs every 5 seconds and starts at most two looks at once: ten
  minutes after the last one, when a turn ends and once more ten seconds later, and when
  the window comes to the front. The tab on screen looks every minute, every 30 seconds
  while checks run. Under a tenth of GitHub's hourly limit only the tab still looks. With no app
  connected the host looks only at requests that are followed.
- A step reads the request again before it sends anything, and sends nothing if the
  request has changed. It only writes to the chat, like a message of the user's, and is
  marked with `Origin::PullRequest`.
- `Verdict::next` is the one step offered: `Ask` sends the agent a message, `Push` pushes the
  branch, the others are a `PullChange` on GitHub. `PullRequest::can_be_merged` looks past open comments, so "Merge"
  can stand beside "Address comments". Which steps there are comes from what GitHub allows the
  user (`Merging`), never from the host's name.
- `change_request` alone changes something on GitHub, for the button, for an app on another
  machine and for the agent. It reads the request, asks `PullReport::allows`, sends the
  change and reads again. A change names the commit it is about, and GitHub is told that commit
  too. If the answer is lost, the second reading decides whether it was done
  (`PullChange::is_done_in`); it is never sent twice.
- "Reply" and "Resolve" are `PullChange`s too. They name a thread and no commit, and GitHub says for
  each thread whether the user may (`ReviewThread::can_reply`, `can_resolve`). A reply counts as sent
  if the thread ends with its words, and is refused if it already does, so it is never sent twice. The agent
  has no tool for either: only the user writes on GitHub. `pull_view/replies.rs` keeps what is being
  written until it was sent or its thread is gone, and says a refusal in the thread itself.
- Looks are numbered (`Pulls::begin`), so one that began before a change cannot put the old
  state back.
- A merge asks first (`Question::Merge`), with a `Proposal` that `core` words. With a merge
  queue there is no method: `gh` too always turns on auto-merge there, and GitHub puts the
  request in the queue.
- A merged request completes its chat once the chat is at rest, read and without work that
  is only here. That happens at most once, not if the user has written since, and is not
  remembered over a restart. `merged_chats` on `keep` turns it off; the app tells each
  machine with `Ask::AfterAMerge`.
- `pull_request_read`, `pull_request_create`, `pull_request_merge` and `pull_request_follow` are `core`'s rules again, for the agent of the
  chat only. They are always listed, because a chat has no request yet when its session
  starts. The merge goes through the permission mode, and is refused if the checkout has work
  that is not in the request, where the button only warns.
- After "Update branch" the checkout here is behind GitHub. The app does not pull.
- What GitHub says is untrusted, also in what goes to the agent: `request_for` puts it
  in a tag it cannot close. The tab draws it with `Folders::Elsewhere(Vec::new())`, so
  drawing a comment never looks at the disk. A thread's file opens only if its path stays
  inside the chat's folder, and a check's page only if it is http.
- The queries and mutations are in `crates/forge/src/*.graphql`. The fixtures were made up from
  GitHub's published schema, because nobody was signed in where they were written. They
  are not recordings. `crates/forge/tools/record.py` records real answers and replaces
  what people wrote; use those as soon as there are any.
- `POLAR_CODE_PULL_REQUEST=<address> cargo test -p polar-forge -- --ignored live` reads one
  real request with the user's `gh`. It changes nothing.

### GitLab

`core`'s `pulls/repository.rs` holds `Site` and `Repository`, and `crates/forge`'s `gitlab.rs` asks
through `glab`. `Forges` sends each question to the site of its repository, and `cli.rs` is what both
share. `forge/tests/gitlab.rs` tests it.

- What the user reads says "merge request" and "!42" there. Take the words from `Site`, through
  `PullRequest::site` and `numbered`, and never write "GitHub", "#" or "pull request" into a text about a
  request that is known.
- A host that nobody is signed in to is asked about again after ten minutes (`Cli::knows`).
- The host's name only suggests the site (`Site::guess`). `Forge::serves` decides it, and
  `Checkout::keep_hosts` writes it into every repository of the checkout. It is saved only where it is not
  what the name suggests, as `gitlab:git.acme.dev/web/shop`.
- `Repository::owner` may be several groups, `acme/web`. Compare with `is_same` and take paths from `path`.
- `glab` without a sign-in asks as nobody, and a private project then looks like one that is not there.
  `or_unseen` asks `glab auth status` before it says which of the two it is.
- A mutation's `errors` stand in a good answer, so `answer::changed` has to read them.
- GitLab merges in the background after it has answered. `wait_for_the_merge` looks until that is over, or
  the second reading would still find the request open.
- GitLab looks at an `UNCHECKED` request only when REST is asked for it (`have_it_checked`).
- `can_update_branch` is always false: a rebase on GitLab rewrites the commits this checkout has.
- `is_by_an_app` is always false: anybody can make a bot there. `can_push` asks the project's members.
- `without_commands` takes the effect from lines such as `/merge` in all that the app sends. Text from a model
  must not get around the merge tool that way.
- The fixtures are made up from GitLab's published schema. `POLAR_CODE_PULL_REQUEST` and the `live` test read a
  merge request too.

### Following one up

`core`'s `pulls/following.rs` holds the rules, with no clock and no process; `engine`'s
`pulls/following.rs` carries them out. `following/tests.rs` has a case for each reason to stay
quiet, and `engine/tests/pulls/following.rs` runs them on a chat.

- `Following` in a chat's `meta.json` says that its request is followed, what the agent was told
  and why it is paused. `PullRequest::news` compares it with what was just read. Failed checks
  and conflicts are told once for each commit, comments up to a time (`comments_until`).
- News is never queued. It is only sent to a chat that is in no turn and has an empty queue. When
  a turn ends the request is read again, so the agent hears of the commit it pushed and not of
  the one before. Do not queue it: a queued one would be out of date when it is sent.
- Checks are told once those that count have ended, or five minutes after the first failure. A
  cancelled one wakes nobody. Nothing is told of checks or conflicts while the checkout has
  commits that are not pushed, because they are about an older one.
- Comments are told two minutes after the last one. GitHub's `publishedAt` is their time, since a
  comment of a review was created long before the review was sent. One that is still pending has
  none and is not heard.
- Only people who can push are heard, and GitHub Apps (`Bot`). GitHub is asked for each person's
  permission (`Forge::can_push`), because the label beside a name does not say it. A no holds
  for an hour. If it cannot be asked, the comments wait. GitHub answers only somebody who can push,
  so for a request to a repository of others only Apps are heard. What the rest wrote is left out
  of the message, also in a thread that is told.
- `Following::is_worn_out` counts the news since the user's last message in the transcript, so an
  agent cannot reset it by turning following off and on.
- A turn that fails or is stopped pauses it in the runtime, and a restart in the first
  `look_at_what_is_due`. A message of the user's, or "Go on", lets it continue. "Go on" tells again
  what is still wrong, but not after a restart.
- It is no activity of the user's: a snoozed chat stays snoozed. Completing the chat ends it, and
  so does a request that is merged or closed.
- Its messages are `Origin::PullRequest` with `is_news`. They never ask for a merge.

### Opening one

`core`'s `pulls/publish.rs` does the git work and `pulls/opening.rs` holds the rules and the
words. `engine`'s `pulls/opening.rs` carries it out, `pull_form.rs` draws the form in the Changes
tab, and `pull_attempt.rs` draws what the form and "Push" share: the stage, Stop and what went
wrong. `publish/tests.rs`, `engine/tests/pulls/opening.rs` and `snapshot/opening.rs` test them.

- `Checkout::opening` says what there is to open, or `None` where there is nothing: no commit and
  no changed file, or no repository on GitHub. `Opening::blocked` says why only the agent can do
  it. In a shared folder that is so once a file is not committed, because it may be another chat's.
- It commits exactly the files that were shown and chosen, with `git commit --only`, and leaves
  the user's index as it was, also after a failure. Hooks run, and nothing goes around one.
- It pushes only the branch that is checked out, under its own name, and never by force. "Push"
  refuses if another branch than the request's is checked out.
- The request goes to the remote that `gh repo set-default` names or `glab` was told to use, else to `upstream`, else to
  where the branch is pushed. The form names it if it is another repository than the branch's.
- Everything is looked at again before the first step, and refused if it is no longer what the form
  showed. `Forge::find` is asked before anything is committed, so a missing sign-in costs
  nothing, and a request that is there already is shown and not opened twice. If the answer to
  creating one is lost, `find` decides.
- What was done stays done after a failure (`Failure::stage`). A chat has one attempt at a time
  (`Known::job`), and a host with one is not idle.
- There is no time limit on a commit or a push, because signing may wait for a touch and a hook
  may run the tests. Stop ends it, with the programs it started.
- Commits and pushes run in the environment of a login shell (`core`'s `login`), or a hook would
  not find what it finds in a terminal. The app starts itself with `environment` in that shell and
  reads what it prints, once, when it is first needed. The host has that environment already.
- `Words` come from the model that names chats (`writer_for`), with the diff, the first message,
  the last answer, earlier commits and the repository's template in a tag they cannot close.
  Without a model it is the chat's title and the template. They only fill fields that are empty.
- `ChangesView` asks what there is to open when the changes, the links or the chat's work change,
  and every ten seconds. The form gets each answer too, so its files are those of now.
- `pull_request_create` pushes what is committed and opens a request, and commits nothing: the
  agent commits by itself. It may do so in a shared folder, but not from the default branch.
- What the app sends the agent about this is marked with `Origin::NewPullRequest`.

### Starting a chat on one

`core`'s `pulls/start.rs` holds what is known of the request (`PullStart`), `worktree/on_request.rs`
makes the worktree, `engine`'s `pulls/starting.rs` reads the request and `home_view/on_request.rs`
draws the switch. `worktree/on_request/tests.rs`, `engine/tests/pulls/starting.rs` and
`snapshot/on_request.rs` test them. The tests reach their repository through a stand-in for `ssh`
(`core.sshCommand`), so that its address can be one of GitHub's.

- There is no list of requests. `pulls::mentioned` finds a link in the message, and the switch is offered
  only if the link's repository is a remote of the picked repo (`Source::has`). Nothing is asked of
  GitHub before it is switched on, and taking the link out of the message switches it off.
- `starts_on` in a new chat's `meta.json` says which request its worktree is still to be made from. git
  alone fetches it, from `refs/pull/<number>/head`, or `refs/merge-requests/<number>/head` on GitLab, so what the chat starts from is the request as it is
  then. `work_in` then links the request, so the chat has it from the first moment.
- `Worktree::base` is where the request left its base, so that the Changes tab shows the whole request.
- The branch has the name it has there, or another one if that is taken here or is the base's. The
  setting `branch.<name>.polar-code-request-branch` keeps the name it has there, and
  `Checkout::name_there` is what is compared with a request and pushed to. Never compare the local name.
- Such a branch is pushed to where it came from: a remote, or the fork's address, written like the
  remote's. If the user may not push there (`PullRequest::can_push`), no step that needs a push is
  offered, and the request cannot be followed.
- A request from a fork is a stranger's code. The person is told so where they choose it
  (`PullStart::warning`). While the app makes its worktree or brings it back, git runs without hooks
  (`Worktree::careful`), because a local hook often runs a script of the checkout, and nothing of
  `.worktreeinclude` is copied, because it may be a secret. Do not loosen either.
- A chat that moves to another machine takes `Worktree::request` along, so the same care is taken there.
  `known_in` looks up what the remote is called on that machine, and a branch there that is not the request's
  own is never moved.
- `Worktree::request` keeps the commit the chat started at. It is on GitHub, so it does not count as lost
  when the worktree goes. While that is only put away, its tip stays under `refs/polar-code/merged/`.

## The agent's tools for the panel

- The app offers each chat an MCP server named `polar`
  (`APP_TOOL_SERVER`), as a `ToolServer` in `SessionOptions`, to harnesses
  that declare `app_tools`. Claude Code gets it with `--mcp-config`, and
  sees the tools as `mcp__polar__browser_*`; its `tool_kind` counts them as
  web use.
- `engine`'s `app_tools.rs` runs the socket, for the app and for the host.
- The server is the app's own program run as `polar-code mcp --socket …
  --chat … --token …`. It speaks MCP on stdio and forwards each call over
  a Unix socket in the temporary folder (`polar-code-<pid>.sock`, mode
  600) to the running app. No network port is opened (decision 4).
- Each chat gets its own random token. The app answers a call only for an
  open chat whose token it carries, and only with that chat's browser.
  `main` checks for the `mcp` argument before any window code.
- A call opens the chat's panel on a browser tab (the first one, or a new
  one) without taking the keyboard, and the tab shows the working mark until
  the answer is back. `BrowserView::run_tool` does the work; the actions run
  as scripts in the isolated world (`polar_browser::Action`), and element
  references from a snapshot (`e12`) live there until the page changes.
- `terminal_read` gives the end of the terminal that the chat's last "Run in terminal"
  ran in, and says whether something still runs there. What it shows is untrusted like
  a page. If there is none the answer is an error that says so. For a chat on another
  machine the app answers it here, since the terminal is here.
- `file_open` shows a file in a tab, at a line if one is given. A file that
  cannot be read is an error and opens nothing. It never takes the keyboard, and
  while the user is typing in the panel it opens the tab behind and says so
  (`Opened::Behind`). It changes nothing and returns no contents. The server's
  instructions tell the agent to show a report or a plan with it.
- Claude Code loads MCP tools on demand through its own `ToolSearch` tool,
  then asks permission with `can_use_tool`, whose `display_name` ("Browser
  Navigate") becomes the approval's title. The `browser-tool` fixture
  records this; it was made with `record.py --mcp-config` against the
  `canned_tools` example, which answers like the app without one.

## Dictation

- The app knows only the `Dictate` trait and the `Event`s of a `Recording`.
  Another speech engine is another `Dictate`. The off-screen tests use a
  stand-in, so they never open a microphone or load a model.
- One thread in `crates/speech` (`worker.rs`) does everything in order:
  download, permission, microphone, live text, final text. A `Recording`
  that is dropped is cancelled, which closes the microphone.
- Speech is read twice. While it is spoken, Parakeet's streaming mode gives
  the live line; the word list has no effect there. When it ends, the whole
  recording is read once more with the word list, and only that text goes
  into the draft.
- Sound is held in memory for one recording, never written to disk, never
  sent anywhere and never logged. Keep it so.
- The microphone runs only while the composer it belongs to is on screen.
  Leaving the chat finishes the recording into that chat's draft.
- With a chat in the panel there are two composers. The shortcut goes to the one
  with the keyboard, and `Dictation::hand_to` finishes a recording in the other, so
  that only one listens.
- The model is pinned by revision, size and hash in `model.rs`, and is kept
  in the data folder's `models`. To move to another, change all of them and
  run the live test.
- `cargo test -p polar-speech -- --ignored --nocapture live` runs the real
  model on a sentence spoken by macOS's `say`. It uses no quota, but
  downloads 731 MB unless `POLAR_CODE_SPEECH_MODELS` names a folder that
  already has the model.
- macOS ends a program that asks for the microphone without saying why, so
  `crates/app/build.rs` puts `Info.plist` into the program. It names no
  bundle identifier: that would move WebKit's data store and lose the
  browser's sign-ins. Its transport setting keeps plain `http` pages, such
  as a local server, loading in the browser. Started from a terminal, the
  permission belongs to the terminal.

## The Mac app

- `scripts/bundle-macos.sh` builds the release program and puts it in
  `target/bundle/Polar Code.app`. It starts from `crates/app/Info.plist` and
  adds what only a bundle needs, the bundle identifier among it, so the program
  run by itself still has none.
- WebKit names its data store after the bundle identifier, so the bundled app
  and `cargo run` do not share the browser's sign-ins. Changing the identifier
  loses the bundled app's sign-ins and its permissions.
- Opened from Finder, the app gets macOS's short `PATH`, not the shell's.
- With a certificate in `POLAR_CODE_SIGN_AS` the bundle gets Apple's hardened
  runtime, which notarizing requires. It takes the microphone away unless
  `Entitlements.plist` asks for it; anything else it guards has to be added there.
  The Mac hosts inside the bundle are signed the same way, without entitlements, or
  Apple refuses the whole app.
- `scripts/release-macos.sh` makes the zip for a release. It refuses changes that
  are not committed, a version whose tag is another commit, and a program that
  links a library outside macOS. Keep it from uploading or tagging by itself.
- `scripts/notices.py` collects the licenses that go into the bundle, those of
  the Linux hosts in it too, and fails if a crate has none. Those of the libraries inside libghostty-vt are copies in
  `crates/ghostty-sys/licenses`, because Zig's download of them is not kept. Check
  them, and the list in the script, when moving the Ghostty pin.

## Tests

- Add a test when it protects behaviour that the types and existing tests
  would miss: saved data, the event contract, state transitions. Skip tests
  for mechanical changes.
- Tests run against the replay harness. Never call a real model from a test.
- `core/tests/sequences.rs` runs `ThreadRuntime` through random orders of what the
  user, the agent and the app can do, against a made-up agent that keeps to the
  contract and remembers what it read. After each step every message must be in one
  place, a paused queue must stay paused and the disk must match. An agent must know
  the chat, and nothing that was taken back. A new way to act on a chat gets an `Op`.
  - Mirrors watch the chat meanwhile, also ones that join late, and must show and offer
    what it does after each patch. `remote/tests/gaps.rs` loses and repeats patches: a
    gap must be an error and must change nothing.
  - After a change to the queue, switching, rewinding or the mirror, run it for longer:
    `PROPTEST_CASES=10000`, with `cargo test -p polar-core --test sequences`. The
    usual 256 cases can miss a rare order.
  - `engine/tests/reports.rs` does the same with a family of chats on a real `Engine`:
    no report may be ready while nobody delivers it.
  - A failure prints its shortest sequence. Turn that into a named test beside the
    others, because the next run tries other sequences.
  - It leaves out attachments, questions, worktrees that are made again, and an agent
    that starts a turn at the moment the user sends. It does not compare the order of
    items that overlapped: the log has them in the order they ended.

## Saved data

- The app was called Polar Chat until 2026-12-21. `core`'s `former_name` runs
  first at startup: it moves the data folder to the new name and leaves a link
  at the old path, because saved chats hold absolute paths into it, and it
  copies WebKit's stores, which are named after the program. The Keychain entry
  keeps its old name, `polar-chat-quran-foundation`; renaming it would lose the
  keys. These are the only places the old name may stay.
- `meta.json` carries a `version`. Files written by older versions must keep
  loading; when the layout changes, add a test that parses the old shape.
- `log.jsonl` is append-only. Never rewrite it in place. A rewind appends
  `{"rewound_to": "<item id>"}`, and reading the log drops that item and
  everything logged between it and that line.
- A crash can cut off the line being written to `log.jsonl`. The next append
  starts on a new line, so the cut-off one stays in the file, and reading skips
  a line that ends too early. Any other damage before the last line is an
  error: do not skip it, or lost messages would go unnoticed.
- `parked` in `meta.json` holds the sessions of harnesses the chat has left, and
  `handoff` says that the one it is on has not read the chat yet. Both are left
  out when empty.
- `rewound` in `meta.json` says the next session has to go back to the
  chat's `resume_cursor`. It is cleared when that session reports itself.
- An attached image is copied into the chat's `images` folder before the
  message is sent, and removed again if it is not sent. An attached file or
  folder is only a path: the agent works on the original.
- `parent` in `meta.json` is the chat that started this one, and `reports_to` the
  chats that wait for its report. Both are left out when empty. Either may name a
  chat that has been deleted.
- `machine_changed` in the log is a move: `from` and `to` name the machines as the app
  calls them, and a missing one is the Mac the app ran on.
- `beside` in `meta.json` makes a chat a side chat: the `chat` it stands beside, which
  may have been deleted, and `was_read`, whether what was said there was handed over.
- A user message in the log has an `origin` if the user did not write it: another
  chat, the reports of several, a button about the chat's pull request or a
  new one, or news of the request it follows.
- `pull_requests` in `meta.json` names the requests of a chat: the repository as
  `host/owner/name`, the number, the branch, and how each stood when it was last read. It is
  left out when empty. Comments, checks and logs are never saved.
- `following` in `meta.json` says that the chat follows its request: which one, since when, why
  it is paused, and in `told` the commit, the failed checks and the time of the last comment the
  agent was told about. It is left out when the switch is off.
- `machines` in `settings.json` lists the other machines, each with a `name`, its
  `ssh` name, a `folder` and its `host_build`. The name is what the app calls it and is
  also the folder of its images. `last_machine` is where the last new chat was started,
  and `any_machine` says that its machine was left to the app. A draft has `any_machine`
  too, beside the `machine` whose choices it shows.
- A draft is a folder in the data folder's `drafts`: `draft.json`, with a `version`,
  and its images in `images`, like a chat's. An attached file or folder is only a path.
- `folder` in a `draft.json` is the folder picked for the draft. Older drafts have
  `repo` instead, the name of a subfolder of the base folder, which is still read
  and no longer written. A draft with neither gets a folder of its own, also an
  older one, which meant the base folder.
- `wants_folder` and `own_folder` in `meta.json` are about a chat's own folder, and
  are left out when false. `repo` is the name of the folder that was picked. In
  files from before any folder could be picked, it is a subfolder of the base.
- `chat_folders` in `settings.json` is where the chats' own folders are made on this
  Mac. Changing it moves nothing: a chat keeps the folder it has.
- `starts_on` in `meta.json` is the pull request that the chat's worktree is still to be made from, and is left
  out once it is there. A draft has it too. `request` in `worktree` is what was fetched: the branch it
  has there, the commit, and whether it came from a fork.
- `carried` in `meta.json` is the commit from another machine that the chat's worktree is
  still to be made from. It is left out once the worktree is there.
- `queue` in `meta.json` holds the messages that wait to be sent, with their
  images already in the chat's `images` folder. Whether one was being steered
  is not saved: after a restart it is an ordinary waiting message.
- A completed chat has `completed_at` in its `meta.json`. Completing is not
  activity, so it leaves `updated_at` alone; a new message reopens the
  chat. An open chat is completed through its runtime, never by saving
  `meta.json` beside it, or the runtime's next save puts the old state back.
- `snoozed` in `meta.json` is a `Snooze`: until a time, or until woken. Nothing
  is scheduled and nothing is written when the time comes. `ThreadMeta::woke_at`
  compares it with the clock, so a chat whose time passed while the app was
  closed is awake at the next start. A snooze that ran out stays in the file
  until the chat is seen, which is how its row knows to say "Woke up". The
  runtime ends one early when a request opens, a turn fails, or the user
  writes or answers. A queued message going out by itself does not
  (`SentBy::Queue`). Like completing, snoozing is not activity.
- `ThreadMeta::section` alone decides whether a chat is ready, running, snoozed
  or completed. Ask it instead of reading `completed_at` or `snoozed`, and pass
  one `now` to everything drawn together.
- A turn that ends sets `unseen` in `meta.json` (a reply or a failure; a
  turn the user stopped sets nothing). The runtime does not know what is on
  screen, so the workspace clears it with `mark_seen`: at once for the open
  chat, else when the chat is opened. Seeing is not activity either.
  `Unseen::Marked` is the user's own mark. It can be put on the open chat, so what
  marks a chat seen only because it is on screen goes through `see_news`, which
  leaves it alone. Opening the chat or writing to it clears it.
- `status_changed_at` in `meta.json` is when a chat last started working,
  stopped working, asked, was answered, or was completed, reopened, snoozed or
  woken. The sidebar's sections (`core`'s `Sections`) are ordered by it through
  `ThreadMeta::in_status_since`, which falls back to `updated_at` for files
  from before it. Do not order the sidebar by `updated_at`, which is
  activity: only a message sent and a turn ended move it. Whether a chat is
  running is asked of its runtime (`is_working`) and never saved, so nothing
  is running after a restart.
- `worktree` in `meta.json` says which worktree the chat works in: its path, the
  repository it came from, its branch and the commit it started at. The chat's
  `working_dir` is inside it, and `repo` still names the original. `left_at` in it
  is where it stood when it was put away, and is cleared when a session starts.
  `merged` in it is the commit of its branch that GitHub merged. `from` is the branch it
  started from, and is missing in files from before the Changes tab.
  It alone does not mean that the folder is gone: ask `Worktree::is_there`.
- Deleting removes the chat's folder (`ThreadStore::delete`, which refuses
  an id that is not a single folder name). An open chat is deleted through
  `ThreadRuntime::delete`, which stops the session first and saves nothing
  after, so a late title or a queued event cannot bring the folder back.
