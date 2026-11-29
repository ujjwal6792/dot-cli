# Dotwarden

Dotwarden (`dw`) keeps your dotfiles, secrets and preferences in sync across your
computers. You track the files you care about, and `dw sync` shares them through a
Git repository that you own. A second computer restores them with one command.
It is built on chezmoi and Git, which come bundled, so you install nothing else.
This is the v1.0.0 release candidate. macOS on Apple silicon is the tested platform.

## Install

There is no download yet; the release comes with `v1.0.0-rc.1`. Until then you
build from source. You need a Rust toolchain, `curl`, and a name and e-mail in
your Git configuration (`git config --global user.name`, `user.email`).

```
git clone <URL of this repository> && cd dot-cli
scripts/fetch-tools
cargo build --release
```

`scripts/fetch-tools` downloads the pinned bundled tools (Git, delta and the file
engine) into `libexec/` and checks their SHA-256 sums. Run `target/release/dw` from the checkout, or link it
onto your `PATH`, for example `ln -s "$PWD/target/release/dw" ~/.local/bin/dw`.
`dw doctor` checks the tools and your Git identity.

## First backup in five minutes

You need a private, empty repository on a Git host. You use its SSH URL below; the
walk shows `git@github.com:you/dotfiles.git`. Here `~/.zshrc` and `~/.gitconfig`
exist.

`dw init` creates the repository and registers this computer as a machine. In a
terminal it asks two questions: whether to set a vault passphrase now (answer `n`
here; see [Secrets and the vault](docs/guides/secrets-and-the-vault.md)), and for
the remote's SSH URL (Enter skips it). If the GitHub CLI `gh` is signed in, it
offers to create the repository for you first. Run `dw` with no repository and it
opens an onboarding screen where you choose New, Clone or Import.

The output below is from a real run in a throwaway home directory. I replaced the
local path of the test remote with `git@github.com:you/dotfiles.git` and left out
the `notes:` line that a local path adds. For a GitHub URL `dw remote add` checks
over HTTPS that the repository is not public, and refuses a public one. The last
line of each output, `next:`, is the command to run next. `URL` in it stands for
your remote.

<!-- walk:start -->
```
$ dw init --name laptop
Initialised repository at ~/.local/share/dotwarden/repo
Registered machine laptop (darwin/macos)

Set a vault passphrase now? [Y/n] n
No vault created; run `dw vault init` when you need one.

Remote for backups: an SSH URL such as git@github.com:you/dotfiles.git (Enter skips): 
No remote added; add one later with `dw remote add origin URL`.
next: dw track ~/.zshrc ~/.gitconfig
```

```
$ dw track ~/.zshrc ~/.gitconfig
Track ~/.zshrc
applies to: all machines
files:
  + ~/.zshrc  (start tracking this file)
Track ~/.gitconfig
applies to: all machines
files:
  + ~/.gitconfig  (start tracking this file)
Apply now? [Y/n] y
applied Track ~/.zshrc (staged 1 path(s); not committed)
applied Track ~/.gitconfig (staged 1 path(s); not committed)
next: dw remote add origin URL
```

```
$ dw remote add origin git@github.com:you/dotfiles.git
Add remote origin (git@github.com:you/dotfiles.git)? [Y/n] y
Added remote origin (git@github.com:you/dotfiles.git)
next: dw sync
```

```
$ dw sync
Sync laptop (main with origin):
  pull    origin has nothing new
  staged  ~/.gitconfig (staged earlier)
  staged  ~/.zshrc (staged earlier)
  commit  sync from laptop: 0 changed, 2 new (~/.gitconfig, ~/.zshrc)
  push    3 commit(s) of main to origin
Commit 2 files and push 3 commits to origin? [Y/n] y
committed a8a9134 sync from laptop: 0 changed, 2 new (~/.gitconfig, ~/.zshrc)
pushed  main to origin
```
<!-- walk:end -->

Your first backup is on the remote. `dw track` asks `Apply now?` only in a terminal;
without one it adds a pending item and prints `next: dw pending apply N`.

## Restore on a new machine

Install dotwarden, set your Git identity, then clone:

```
$ dw clone --name desktop git@github.com:you/dotfiles.git
Cloned repository at ~/.local/share/dotwarden/repo
Registered machine desktop (darwin/macos)
Pushed the machine registration to origin
1 incoming file(s) (1 replaces an existing file)
next: dw sync
```

Without `--name` it asks for the machine's name. `dw clone` writes nothing into your
home directory: the files are Incoming until `dw sync` applies them. Before it
overwrites a file that already exists, sync takes a snapshot of it:

```
$ dw sync
Sync desktop (main with origin):
  pull    origin has nothing new
  apply   ~/.zshrc (replaces a file dotwarden never wrote here)
Apply 1 incoming file? [Y/n] y
applied ~/.zshrc
snapshot 20261118T193013Z-9770 holds what apply replaced; undo with `dw snapshot restore 20261118T193013Z-9770`
```

If the repository has a vault, `dw clone` does not ask for the passphrase. Run
`dw vault unlock`, or let `dw sync` ask. See the vault guide.

## Everyday use

`dw sync` is one backup round. In order, it:

1. pulls what other machines pushed (fast-forward only);
2. applies Incoming changes to files you have not edited, after a snapshot;
3. stages every Local and New change and commits them;
4. pushes.

In a terminal it shows this plan and asks one question that names the action, such
as `Commit 1 file and push to origin? [Y/n]`; it asks nothing when it has nothing
to write. A conflict stops it before anything is staged (exit 5): run
`dw resolve PATH`, then `dw sync` again. A locked vault is handled by the rule in the
vault guide (exit 4). History that diverged stops the pull; `dw pull --help` says how
to go on. Without a terminal, `dw sync` commits and leaves the push as a pending
item (exit 3) unless you pass `--yes`.

`dw status` shows the machine, branch, backup state, pending items, Local, Staged
and Incoming files, and a `Next:` block with up to three commands:

```
$ dw status
Machine:       laptop (darwin/macos)
Branch:        main @ 09691ad
Upstream:      origin/main (ahead 0, behind 0)
Remotes:       origin
Backup state:  last pushed today · 1 unbacked
Pending items: 0
Tracked:       2 files, 0 folders
Local: 1
  modified  ~/.zshrc
Vault:         none
Repository:    ~/.local/share/dotwarden/repo
Next:
  dw sync
```

The backup state line is left out when everything is pushed.

`dw undo` takes back the last local action: a track, a stage, a discard (from its
snapshot) or a commit that is not pushed yet. `dw undo --list` shows the journal. It
never touches a remote, and it refuses when something changed since the action
(exit 7).

`dw` with no arguments opens the terminal screen on 2 Changes, as lazygit opens
on its files: what changed in your tracked files, what waits to be pushed
(`↑2 to push`) or pulled (`↓1 to pull`). 1 Status is the branch and backup state,
3 Git the history.
4 Machines appears once a second machine is registered, and the Pending pane (0)
only while it holds items, such as an agent's request. `t` opens the file
browser over the whole screen, laid out as yazi (the folder above, the folder,
a preview): Space tracks or untracks, `Esc` or `q` goes back. Move with `j`/`k`, switch with `Tab` or
the numbers. `x` lists the actions of the focused panel and `?` lists every key.
Actions happen at once, as in lazygit, and `z` takes back the last one. These
keys come from the action table:

| Key | Where | Does |
| --- | --- | --- |
| `S` | everywhere | sync (shows the plan, `y`/`n`) |
| `f` `p` `P` | everywhere | fetch, pull, push |
| `z` | everywhere | undo |
| `W` | everywhere | review pending items |
| `t` | everywhere | open the file browser |
| `Space`, `a` | file browser | track or untrack the file, all files of the folder |
| `Space`, `c`, `d` | Changes, a local change | stage, commit, discard |
| `Space` | Changes, a staged change | unstage |
| `a` | Changes | stage all; unstage all when nothing is left to stage |
| `Space`/`Enter`, `a` | Changes, an incoming change | apply, apply all |
| `Enter` | Changes, a conflict | resolve |
| `Enter`, `-`, `=` | Changes, a folder | open or close it, close all, open all |
| `]` | Git | next tab |
| `V`, `@` | everywhere | Values screen, command log |
| `q` | everywhere | quit |

Preferences and a Settings screen exist; this README does not cover them yet.

## Working with agents

An automated assistant (an agent) runs `dw` through its command line. dotwarden
recognises one when `DOTWARDEN_AGENT=<name>` is set, or when `AI_AGENT`,
`CLAUDECODE`, `OPENCODE`, `CODEX_SANDBOX`, `CURSOR_AGENT` or `GEMINI_CLI` is set and
stdin or stdout is not a terminal. A person who types in an agent's terminal still
acts as themselves. `dw activity` lists who ran what (command, actor and exit code
only). `dw skill --install DIR` installs the instructions an agent reads.

An agent may do these without asking: read anything except secret values; track,
untrack, import, stage, unstage, assign and commit; sync (its push becomes a pending
item); add a secret's name as a placeholder (`dw values add-secret NAME
--placeholder`); and add pending items.

What needs a human becomes a pending item marked with the agent's name, and the
command exits 3:

```
$ DOTWARDEN_AGENT=fable dw sync
Sync desktop (main with origin):
  pull    origin has nothing new
  stage   ~/.zshrc
  commit  sync from desktop: 1 changed, 0 new (~/.zshrc)
  push    1 commit(s) of main to origin (waits for a human's approval)
staged  ~/.zshrc
committed 0f37a91 sync from desktop: 1 changed, 0 new (~/.zshrc) (Agent: fable)
waiting for a human: #1 Push main to origin
next: ask the human to run `dw approve 1`
```

That covers push, discard, applying over local changes, rewriting pushed history,
deleting a branch, retiring a machine, adding or removing a remote and confirming
that a remote is private. You approve in a terminal:

```
$ dw approve
#1 Push main to origin — requested by fable
  0f37a91 sync from desktop: 1 changed, 0 new (~/.zshrc)
Push 1 commit of main to origin? [y/N] y
approved #1: pushed 1 commit(s) of main to origin
```

`dw approve` walks the items that need a human one at a time with a preview made at
that moment; `y` approves, `n` keeps, `q` stops. `dw approve 1 2` names items. A
pending push pushes whatever is on the branch when you approve, not what was there
when the agent asked. Without a terminal, `dw approve` lists the items and exits 3.
In the screen, a line above the panels says who is waiting, and `W` opens the
review. Your own pending items stay with `dw pending apply`.

An agent can never set or read a secret's value, unlock the vault, or approve
anything. Those commands refuse with exit 2 or leave a pending item. This guards
against an agent's mistakes. It is not a security boundary against a hostile process
running as the same user.

## Exit codes

| Code | Meaning | A script should |
| --- | --- | --- |
| 0 | Done. | Go on. |
| 1 | Error. | Read stderr and stop. |
| 2 | Usage: wrong arguments, or an answer that needs a terminal. | Fix the command line. |
| 3 | Needs approval; the request is a pending item. | Stop and tell a person to run `dw approve`. |
| 4 | The vault is locked. Files that need it were skipped; the rest was done. | Ask a person to run `dw vault unlock`, then run it again. |
| 5 | Conflict: a file changed here and in an incoming change. | Ask a person to run `dw resolve PATH`, then run it again. |
| 6 | Refused: the remote is public. | Use a private repository. |
| 7 | Stale: what the command meant to change has changed since. | Look at the state with `dw status`, then decide again. |

I produced every code from 0 to 7 in a real run: 0 `dw status`; 1 `dw track` of a
missing file; 2 `dw nosuch`; 3 an agent's `dw sync` and `dw approve` without a
terminal; 4 `dw sync` with a locked vault; 5 `dw sync` after both machines edited a
line; 6 `dw remote add` of a GitHub URL whose public check was answered "public" by a
stand-in for the network probe; 7 `dw pending apply` of an item whose file changed.

## Platform status

- macOS on Apple silicon (arm64): tested; the only stable target of v1.0.
- Linux x86-64: built and tested by CI from the first release candidate, offered as
  a prerelease asset only. It becomes a stable target in v1.1, after it is checked
  on a real machine. Not tested here.
- Intel Macs: not supported.
- Linux arm64: pinned, not published.

## Where the rest is

- [Migrating from a bare git repository](docs/guides/migrating-from-a-bare-repo.md)
- [Secrets and the vault](docs/guides/secrets-and-the-vault.md)
- `dw <command> --help` for every command and flag.
- Man pages and shell completions: `scripts/gen-share` writes `share/man/man1` and
  `share/completions` (bash, zsh, fish, elvish, PowerShell). `dw man` and
  `dw completions <shell>` print one to the terminal.
- [The specification](docs/spec.md) and the [glossary](GLOSSARY.md).
