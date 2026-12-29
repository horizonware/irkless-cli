<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/readme/logo-dark.svg">
  <img src=".github/readme/logo-light.svg" alt="Irkless" width="88" height="88">
</picture>

# Irkless for the terminal

irkless-cli is a feature-rich, desktop-class task manager for people who spend their
day in the terminal. It's a fullscreen TUI, with comprehensive keyboard and mouse
support, task organisation via areas, projects, tags, dates, guided reviews and so much
more. Run it free and standalone, or with an
[Irkless subscription](https://www.irkless.com/pricing/?utm_source=github&utm_medium=readme&utm_campaign=cli)
to sync one list between all your devices.

[![Licence: Apache-2.0](https://img.shields.io/badge/licence-Apache--2.0-b4402f)](LICENSE)
[![Platforms: macOS, Linux, WSL](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20WSL-17181b)](#install)
[![Built with Rust](https://img.shields.io/badge/built_with-Rust-17181b)](https://www.rust-lang.org/)
[![Tests](https://github.com/horizonware/irkless-cli/actions/workflows/cargo-test.yml/badge.svg?branch=release%2F0.2&event=push)](https://github.com/horizonware/irkless-cli/actions/workflows/cargo-test.yml?query=branch%3Arelease%2F0.2+event%3Apush)

[irkless.com](https://www.irkless.com/?utm_source=github&utm_medium=readme&utm_campaign=cli) ·
[Install](#install) ·
[Getting started](#getting-started) ·
[Sync](#sync)

<br>

<img src=".github/readme/intro.gif" alt="Irkless running in a terminal: moving through lists with the keyboard, capturing a task and filing it into a project" width="100%">

</div>

<br>

Everything you need to do, in one list you trust, right where you work. You write a
task down the moment you think of it, sort it into areas and projects when you have a
minute, and a short weekly review catches anything that's slipping. Inbox, Today,
Upcoming and Someday keep everything else out of the way until you need it.

## What it's like to use

- Press `n` and type `Call Sam friday #calls (bring the contract)`. Irkless files the
  date, the tag and the note for you.
- Move with `j` and `k`, switch lists with a single key, and press `?` whenever you
  forget one. The mouse works too, drag and drop included.
- Press `;` and every row on screen gets a two-letter label. Type it to jump there.
- Repeats are written the way you'd say them: `every weekday`, `monthly on the last fri`,
  `every 3 days after done`.
- `Ctrl+Z` undoes your last change, and `Ctrl+Y` puts it back.
- Everything runs from a local copy, so it keeps working when the train goes into a tunnel.
- There's a weekly review, a forecast by date, subtasks, checklists, tags and themes.

<table>
  <tr>
    <td width="50%"><img src=".github/readme/project-review.webp" alt="Weekly review, one project at a time"><br><sub>The weekly review, one project at a time.</sub></td>
    <td width="50%"><img src=".github/readme/quick-capture.webp" alt="Capturing a task without leaving the list"><br><sub>Capturing a task without leaving the list.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/readme/forecast-view.webp" alt="Forecast view, tasks grouped by date"><br><sub>The forecast, grouped by date.</sub></td>
    <td width="50%"><img src=".github/readme/theme-picker.webp" alt="Choosing a colour theme"><br><sub>Picking a theme.</sub></td>
  </tr>
</table>

## Install

With Homebrew, on macOS or Linux:

```bash
brew install horizonware/tap/irkless
```

With Cargo, if you already have Rust 1.91 or newer:

```bash
cargo install --locked irkless
```

Or with the install script, on macOS, Linux or WSL:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/horizonware/irkless-cli/releases/latest/download/irkless-installer.sh | sh
```

On Windows, we only test under WSL. Install with Cargo or the install script
inside your WSL distro.

There's also an experimental native Windows build. We don't test it, so expect
rough edges, and please [open an issue](https://github.com/horizonware/irkless-cli/issues)
if something breaks:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/horizonware/irkless-cli/releases/latest/download/irkless-installer.ps1 | iex"
```

Each [release](https://github.com/horizonware/irkless-cli/releases/latest) also has
downloads for macOS (Apple silicon and Intel), Linux (x86-64 and Arm) and
Windows (x86-64, experimental), with checksums.

Irkless looks its best with a [Nerd Font](https://www.nerdfonts.com/) and a terminal
that supports true colour, such as Ghostty, kitty, WezTerm, iTerm2 or Alacritty.
`irkless healthcheck` tells you whether yours is ready. Set
[`NO_COLOR`](https://no-color.org/) to draw without colour: bold, dim and reversed
text still show the selection and focus.

<details>
<summary>Building from source</summary>

```bash
git clone https://github.com/horizonware/irkless-cli
cd irkless-cli
cargo build --release   # the binary is target/release/irkless
```

</details>

## Getting started

To look around first, `irkless mock` opens the app on sample data, with no setup. The [quick tour](#a-quick-tour) below uses it.

When you're ready to use it for real, pick one of these:

| | On this computer | Synced everywhere |
|---|---|---|
| Account | None | An [Irkless subscription](https://www.irkless.com/pricing/?utm_source=github&utm_medium=readme&utm_campaign=cli) |
| Your tasks are kept | In JSON files on your disk | On our servers, and on each of your devices |
| Cost | Free | $6 a month, after 30 days free |

**On this computer.** Create a profile and answer `offline` when it asks for the mode.
Setting `IRKLESS_PROFILE` makes it the one that opens by default.

```bash
irkless --new-profile local      # Mode [online/offline]: offline
export IRKLESS_PROFILE=local     # put this in ~/.zshrc or ~/.bashrc
irkless
```

**Synced everywhere.** Start a [free trial](https://www.irkless.com/pricing/?utm_source=github&utm_medium=readme&utm_campaign=cli)
(you won't need a card), then sign in:

```bash
irkless login
irkless
```

The first launch walks you through the basics.

## A quick tour

It's easier to learn with something to play with, so start on the sample data:

```bash
irkless mock
```

Nothing you do in mock is saved, so try anything. Two keys get you out of trouble:
`?` lists every key, and `Esc` backs out of whatever you're in. `Ctrl+K` shows a
panel of the keys that work where you are.

1. **Look around.** `j` and `k` move up and down, `Tab` moves between the sidebar,
   the task list and the info pane, and `Enter` opens what's selected. Jump to a
   list with `i` Inbox, `t` Today, `u` Upcoming, `s` Someday, `w` Waiting For or
   `d` Delegated. `[` and `]` go back and forward, like a browser.
2. **Make an area.** Press `C` then `A`, name it ("Home"), and save with `Ctrl+S`.
3. **Add a project to it.** Press `C` then `P`, name it ("Redecorate the hall"),
   press `Tab` and choose your new area with `j`/`k`, and save with `Ctrl+S`.
4. **Add tasks.** With the project selected in the sidebar, press `n` and type a
   task on one line. New tasks go into the project you're looking at, and the line
   can hold everything at once:

   ```
   Buy paint #shopping (two tins, matt white) friday
   ```

   That's the title, a tag, a note in brackets and a due date. `@` files the task
   somewhere else as you type (`Tab` accepts the suggestion), and `d:` makes a date
   the start date instead (`d:monday`). `N` opens the full form, and `Ctrl+N` adds
   several tasks at once.
5. **Edit a task.** Select it and press `e`. `Tab` moves through the fields: tags,
   notes, start and due dates, flag, Today, repeat. Save with `Ctrl+S`. Dates take
   plain words, such as "next tuesday" or "in 3 days".
6. **Reorder.** `J` and `K` move the selected task down and up. `L` nests it under
   the task above as a subtask, and `H` brings it back out.
7. **Organise.** `Space` completes a task, `f` flags it, `M` moves it to another
   project or area, and `m` then `t`, `s` or `w` sends it to Today, Someday or
   Waiting For. To change several at once, mark them with `x` and use the same keys.
   `Ctrl+Z` undoes and `Ctrl+Y` redoes.
8. **Attach a file.** `Tab` to the info pane, choose "Attach file…" and press
   `Enter`. `Tab` completes the path as you type. Files are kept on our servers,
   so this needs the [synced version](#sync); mock and local profiles tell you so.
   `Enter` on an attachment opens it: text files (`.txt`, `.md`, `.csv`, `.json`, …)
   in the app, PDFs, images, audio, video and office documents in your system viewer.
   `D` on an attachment saves a copy of any type: it offers your Downloads folder
   and never replaces a file that is already there. If the app is killed while it
   writes, a hidden `.irkless-….part` file can stay in that folder; delete it.
   A terminal that can show images, such as Ghostty, WezTerm, kitty or iTerm2, also
   shows a preview of the selected image.
9. **Search.** `/` finds tasks, projects, areas, tags and lists as you type. `↑`
   and `↓` choose a result and `Enter` goes to it. `;` followed by the two letters
   shown beside a row jumps straight to it.
10. **Change the view.** `1` to `7` switch the sidebar between Lists, Tags, Review,
    Forecast, Collections, Logbook and Trash. In the task list, `a`, `r`, `o` and
    `c` filter to actionable, remaining, other people's and completed tasks, and `A`
    shows everything again. `F` and `O` show only flagged or overdue tasks, and `v`
    groups tasks by status.

`T` changes the theme, and `q` quits.

## Sharing a local list between computers

A local profile is just a folder:

```text
~/.irkless/profiles/local/
├── profile.json
└── data/prod/
    ├── tasks.json      # plus projects, areas, tags, collections and plans
    └── config.json     # your theme and preferences
```

So if you want the same list on a laptop and a desktop without an account, put that
folder somewhere that already syncs, and link it back into place on each machine:

```bash
# First machine: move the profile into your synced folder, then link it back
mv ~/.irkless/profiles/local ~/Sync/irkless-local
ln -s ~/Sync/irkless-local ~/.irkless/profiles/local

# Every other machine: just the link
mkdir -p ~/.irkless/profiles
ln -s ~/Sync/irkless-local ~/.irkless/profiles/local
```

[Syncthing](https://syncthing.net/) works well and needs no cloud account. Dropbox,
OneDrive and Google Drive are fine too. With iCloud Drive, keep the folder downloaded,
or macOS may move the files off the disk.

If you'd rather use git, this shell function pulls before Irkless starts and commits
when you quit:

```bash
# ~/.zshrc or ~/.bashrc, with ~/irkless-tasks as a git repo linked as above
irk() {
  git -C ~/irkless-tasks pull --quiet --rebase
  IRKLESS_PROFILE=local irkless "$@"
  git -C ~/irkless-tasks add -A
  git -C ~/irkless-tasks commit --quiet -m "tasks $(date '+%F %T')" && \
    git -C ~/irkless-tasks push --quiet
}
```

The empty `.lock` files that appear there keep several windows on one computer apart. They
do nothing between computers, so leave them out of git if you like.

One catch: this copies files around, it doesn't merge changes. Use one
computer at a time and quit before you switch. If two machines do change the list before
they sync, your sync tool will keep one version and save the other as a conflicted copy
for you to sort out.

## Sync

Irkless sync is the paid side of Irkless, and it's how we keep the lights on.

It sends each change on its own rather than whole files, so editing on your phone and
your laptop on the same afternoon doesn't leave you choosing between two copies. Your
list is on the web and in this app, and the Apple apps will join them when they're out.
You can also ask your [AI assistant](https://www.irkless.com/family/ai/?utm_source=github&utm_medium=readme&utm_campaign=cli)
to add or find tasks for you.

It's $6 a month or $60 a year, with 30 days free first and no card needed to start.
The price you join at stays yours for as long as you're subscribed.

<p align="center">
  <a href="https://www.irkless.com/pricing/?utm_source=github&utm_medium=readme&utm_campaign=cli"><b>Start a free trial at irkless.com</b></a>
</p>

### More than one window

You can have irkless open in several windows and run commands like `irkless tasks` beside
them. A change made in one shows up in the others after a moment. If two windows change
different things about a task, both changes stay; if they change the same thing, the later
one counts. Undoing a change puts the whole task back as it was before that change.
An undo waits while another window is sending that change. If that never ends, because the
other one was stopped or hangs, irkless says so after a minute or so and leaves the task as
it is.

Older versions of irkless don't know that others are there, so while one of those is open a
change can still get lost now and then. After an update, restart all your windows.

If a window says that another one doesn't let go of the files, that one hangs: close it and
try again.

### More than one account

Each account's data stays its own. When you sign in to a different account on the same
profile, irkless moves the data that's there, unsynced changes included, to
`~/.irkless/profiles/<profile>/other-accounts/prod/`, in a folder named after its email.
Sign in to that account again and it comes back.

Sometimes your account was the last to sign in, but none of the synced items in the data on
this computer are in it. That's expected if you emptied the account, or restored it from a
backup. It also happens with data from an older version, when someone else used irkless on
this computer before you. irkless can't tell which, so it asks:

- **Yes** adds what never left this computer to *your* account. Only say yes if nobody else's
  data can be in there. Changes to synced items aren't added. A task whose project, area or
  parent is gone goes to your Inbox, unless it's still in another list. All the data as it
  was is first copied to `other-accounts/prod-copies/`; irkless never reads that copy again.
  Changes the server refused earlier (`set_aside.jsonl`) stay only in that copy.
- **No** moves the data to `other-accounts/prod/`, and `irkless login` asks again.

If irkless couldn't tell whose data it was, the folder is called `unknown` and stays
there. To look at it, quit irkless and swap the folders yourself:

```bash
cd ~/.irkless/profiles/default
mv data/prod other-accounts/prod/mine       # your own data waits here
mv other-accounts/prod/unknown data/prod
mv data/prod/sync_state.json data/prod/sync_state.before
irkless --offline                           # shows it, without syncing
```

To use it, start plain `irkless` next. Tasks that never synced are added to the account
you're signed in to; if there's more than that, irkless asks first. Your own data comes
back by itself at the start after that, if any of it still has to sync. (If not, your
account has all of it, and `other-accounts/prod/mine` can go.)

To put everything back as it was instead:

```bash
cd ~/.irkless/profiles/default
mv -f data/prod/sync_state.before data/prod/sync_state.json
mv data/prod other-accounts/prod/unknown
mv other-accounts/prod/mine data/prod
```

## Using it from scripts

Every list can be read without opening the app:

```bash
irkless today --count                       # a number for your status bar
irkless inbox --format json | jq '.[].title'
irkless tasks --filter "invoice"
```

`irkless --help` lists the others, and `irkless tasks --help` the options. To sign in from
a script, pass the password on stdin so it stays out of your shell history:

```bash
printf '%s' "$IRKLESS_PASSWORD" | irkless --credential-stdin login
```

To keep your own copy of your data, `irkless export` downloads it from your account:

```bash
irkless export                        # everything, as JSON, in the current folder
irkless export --format csv -o ~/tasks.csv
irkless export --format backup --zip  # the full backup, attachment files included
```

It won't replace an existing file unless you pass `--force`.

## Keys you'll use most

Press `?` in the app for the full list.

| Key | Does | Key | Does |
|---|---|---|---|
| `j` `k` | Move down, up | `Tab` | Switch column |
| `n` | New task | `Space` | Complete |
| `/` | Search | `;` + 2 keys | Jump to any row |
| `J` `K` | Reorder | `M` | Move to a project or area |
| `Ctrl+Z` | Undo | `Ctrl+Y` | Redo |
| `T` | Theme | `?` | Every other key |

## Preferences

A few settings have no key yet. They live in each profile's `config.json`
(`~/.irkless/profiles/<profile>/data/prod/config.json`, next to your tasks). Quit
Irkless, edit the file, and start it again. A key you leave out takes its default.

| Key | Values | Default | Does |
|---|---|---|---|
| `theme_id` | a theme name, such as `nord` or `github-light` | `catppuccin-mocha` | The colour theme. `T` picks one and saves it here |
| `due_date_display` | `relative`, `absolute` | `relative` | `relative` names the weekday for dates in the next six days; `absolute` always shows the date |
| `undo_max_steps` | `1` to `20` | `10` | How many steps `Ctrl+Z` can undo in each view |
| `trash_retention_days` | days | `30` | How long trashed items stay in Trash. With an account, the server's setting wins |
| `auto_logbook` | `true`, `false` | `false` | Moves completed tasks and projects to the Logbook on its own, once they are older than `auto_logbook_days`. It runs after Irkless has checked in with the server, at most once an hour. A subtask waits for its parent. It needs an account, so an offline profile never does it |
| `auto_logbook_days` | `1` to `365` | `7` | How many days a completed item waits before `auto_logbook` moves it |

```json
{
  "theme_id": "nord",
  "due_date_display": "absolute",
  "undo_max_steps": 20
}
```

A few environment variables help too:

| Variable | Does |
|---|---|
| `IRKLESS_PROFILE` | The profile plain `irkless` opens |
| `NO_COLOR` | Draws without colour |
| `IRKLESS_NO_IMAGES` | Turns off image previews |
| `IRKLESS_NO_KITTY` | Turns off the enhanced keyboard mode, for a terminal that claims to support it and then misbehaves |

## Other ways to use Irkless

- [Web](https://www.irkless.com/?utm_source=github&utm_medium=readme&utm_campaign=cli), the full app in any browser.
- [Mac](https://www.irkless.com/family/mac/?utm_source=github&utm_medium=readme&utm_campaign=cli) and [iPhone and iPad](https://www.irkless.com/family/ios/?utm_source=github&utm_medium=readme&utm_campaign=cli), with Apple Watch, on the way.
- [AI assistants](https://www.irkless.com/family/ai/?utm_source=github&utm_medium=readme&utm_campaign=cli), through our MCP integration.

## Feedback

Found a bug or have an idea? Please [open an issue](https://github.com/horizonware/irkless-cli/issues).
Irkless subscribers can also post on the [Irkless Community forum](https://community.irkless.com/).

You're welcome to fork the code and explore. The CLI is still changing quickly,
though, so we won't be taking pull requests for a little while.

You're welcome to call the Irkless API from your own tools with your own account.
That use isn't supported, the API can change without notice, and our
[Terms of Service](https://www.irkless.com/terms/) apply.

## Licence

Apache License, Version 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

"Irkless" and the Irkless logo are trademarks of Horizonware Ltd. You're welcome to
fork the code, but please give your fork a different name, and don't present it as the
official app.

<br>

<p align="center">
  <sub>Made by a small, independent team. <a href="https://www.irkless.com/?utm_source=github&utm_medium=readme&utm_campaign=cli">irkless.com</a></sub>
</p>
