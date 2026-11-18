# Migrating from a bare git repository

You keep your dotfiles in a bare repository, usually `~/.dotfiles` or `~/.cfg`, and
use an alias such as:

```
alias dot='git --git-dir=$HOME/.dotfiles --work-tree=$HOME'
```

`dw import` starts tracking the files that setup holds. This guide takes you from
there to your first sync. Every output below is from a real run in a throwaway
home directory with such a repository (four files: `~/.gitconfig`, `~/.zshrc` with a
token in it, and two files in `~/.config/nvim`).

## What import does, and what it does not

Import reads the list of files in the bare repository and tracks those files as they
are in your home directory now.

- It does not carry over the history. Your new repository starts fresh.
- It never writes to the bare repository. In the test run no file in `~/.dotfiles`
  had a newer modification time than before the import, and its log was the same.
- It does not change any file in your home directory.
- It does not push anything. The files become pending items first.
- It skips what it cannot track and tells you why: files that no longer exist,
  hidden files, files outside your home directory and files that hold secrets while
  there is no vault.

A folder whose files were all listed becomes a tracked folder. New files that
appear in it later are shown as New changes, and you stage them yourself.

## 1. Create the repository

`dw init` makes a new repository and registers this computer as a machine. Answer
`n` to the vault question for now, and press Enter to skip the remote:

```
$ dw init --name laptop
Initialised repository at ~/.local/share/dotwarden/repo
Registered machine laptop (darwin/macos)

Set a vault passphrase now? [Y/n] n
No vault created; run `dw vault init` when you need one.

Remote for backups: an SSH URL such as git@github.com:you/dotfiles.git (Enter skips): 
No remote added; add one later with `dw remote add origin URL`.
next: dw track ~/.zshrc ~/.gitconfig ~/.config/nvim/init.lua
```

The `next:` line suggests tracking single files. You are importing instead, so ignore
it. (`dw` with no repository opens a screen where Import is one of three starts, and
it asks for the bare repository's path.)

## 2. Look before you import

`--dry-run` shows the grouping and the skips and changes nothing:

```
$ dw import --bare ~/.dotfiles --dry-run
Import from ~/.dotfiles at 9aba5bc: 4 listed path(s) → 1 tracked folder(s), 1 single file(s), 1 skipped
Tracked folders:
  ~/.config/nvim (2 file(s))
Single files:
  ~/.gitconfig

Dry run: nothing was changed. Would add 2 item(s).

skipped ~/.zshrc: possible secret (line 2, GITHUB_TOKEN) — run `dw vault init`, then track again: the secret moves to the vault
```

With more than eight paths the lists are capped; `--verbose` prints every path.

## 3. Create the vault first if files hold secrets

dotwarden does not put a file it recognises as holding a secret into the repository
as plain text. Without a vault it skips the file, as above. With a vault it tracks
the file, stores the secret in the vault and leaves a reference in the file. So when the
preview skips files for this reason, create the vault now. The
[vault guide](secrets-and-the-vault.md) explains the passphrase and the recovery code.

```
$ dw vault init
The passphrase protects the secrets in the vault; every machine needs it to unlock them.
New vault passphrase: 
Repeat the passphrase: 
Recovery code (shown once; store it somewhere safe, offline):
  DMUF-WN6K-P7NO-CZJL-OEGQ-ZJQB-4W6P-2ZLJ
Type "I saved it" once the recovery code is stored (q quits): I saved it
Vault created and unlocked; its files are staged.
next: dw sync
```

Run the preview again. Nothing is skipped now:

```
$ dw import --bare ~/.dotfiles --dry-run
Import from ~/.dotfiles at 9aba5bc: 4 listed path(s) → 1 tracked folder(s), 2 single file(s), 0 skipped
Tracked folders:
  ~/.config/nvim (2 file(s))
Single files:
  ~/.gitconfig
  ~/.zshrc

Dry run: nothing was changed. Would add 3 item(s).
```

dotwarden finds secrets by the patterns it knows, such as key blocks, tokens with a
known prefix and cloud keys. It can miss one. In another test run, a `~/.aws/credentials`
file had its `aws_access_key_id` line replaced by a reference while the
`aws_secret_access_key` line stayed in the file as plain text. Read your files
yourself before the first push, and keep the vault flow for anything you add by hand
(`dw values add-secret`, then `dw values wire`).

## 4. Import and review

```
$ dw import --bare ~/.dotfiles
Import from ~/.dotfiles at 9aba5bc: 4 listed path(s) → 1 tracked folder(s), 2 single file(s), 0 skipped
Added 3 pending item(s).
next: dw pending apply 1 2 3
```

`dw pending` lists the items. `dw pending apply 1 2 3` applies them: each stages its
files, and nothing is committed yet. (`dw import --apply` does both steps at once.)

```
$ dw pending apply 1 2 3
applied #1 Track folder ~/.config/nvim (2 files) (staged 3 path(s); not committed)
applied #2 Track ~/.gitconfig (staged 1 path(s); not committed)
applied #3 Track ~/.zshrc (staged 3 path(s); not committed)
```

## 5. First sync

Add a private remote (an SSH URL; the run below used a local path), then sync:

```
$ dw remote add origin git@github.com:you/dotfiles.git
$ dw sync
Sync laptop (main with origin):
  pull    origin has nothing new
  staged  ~/.config/nvim/init.lua (staged earlier)
  staged  ~/.config/nvim/options.lua (staged earlier)
  staged  ~/.gitconfig (staged earlier)
  staged  ~/.zshrc (staged earlier)
  staged  shared: values (GITHUB_TOKEN) (staged earlier)
  staged  shared: tracked folders and assignments (staged earlier)
  staged  shared: vault (staged earlier)
  staged  shared: vault (staged earlier)
  staged  shared: vault (staged earlier)
  staged  shared: vault (staged earlier)
  commit  Import from ~/.dotfiles at 9aba5bc
  push    3 commit(s) of main to origin
Commit 10 files and push 3 commits to origin? [Y/n] y
committed 11b8577 Import from ~/.dotfiles at 9aba5bc
pushed  main to origin
```

The `shared:` lines are the vault and the values, which every machine reads. Your
files and secrets are now backed up. On other machines, restore with `dw clone`.

## Going back

- `dw undo` takes back the last local action: the pending items you applied, a stage,
  or the sync's commit while it is not pushed. `dw undo --list` shows what it can
  take back. Once the commit is pushed, `dw undo` refuses it; `dw untrack` stops
  tracking a file and every machine keeps its copy.
- Snapshots cover your home directory: before `dw sync` or `dw discard` overwrites
  a file, it saves the file. `dw snapshot` lists them and
  `dw snapshot restore ID` brings them back.
- Import never touched the bare repository, so your alias keeps working. Do not use
  both tools on the same files for long: each would commit its own view of them.
  When you are sure, delete `~/.dotfiles` yourself; dotwarden never does.
