# Secrets and the vault

The vault holds your secrets: tokens, passwords and private keys. Everything else in
the repository stays readable. This guide explains how the vault is made, unlocked
and recovered, how sync treats it, and what it does not protect. Every output is
from a real run in a throwaway home directory.

## Create the vault: passphrase and recovery code

`dw vault init` asks for a passphrase twice, then shows a recovery code once. The
passphrase has at least eight characters. The vault is written only after you type
`I saved it`; if you stop before that, nothing is created.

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

(`dw init` offers the same flow as its first question.) Passphrases are read only
from a terminal and only from a person: not from arguments, the environment or a
pipe, and never for an agent. Keep the recovery code offline. Anyone who has it can
set a new passphrase. The code is not shown again. The next `dw sync` shares the
vault with your other machines.

## Secrets, encrypted files and references

A secret is one named value in the vault. Its name is visible; its value is not.

- `dw values add-secret NAME` asks for the value (hidden) and stores it. A new
  secret needs no unlock. `--placeholder` adds only the name, which is what an agent
  may do; you set the value later.
- When you track a file that holds a recognised secret, the secret moves into the
  vault and the file keeps a reference. Your home directory still holds the real
  value, so the file works as before. Other machines get the value when they unlock.
- A reference is a placeholder that names a secret or variable. To turn a value that
  is already in a tracked file into a reference, stage the file, then wire it:

```
$ dw values add-secret API_KEY
Value of API_KEY: 
secret API_KEY stored in the vault (staged)
$ dw stage ~/.zshrc
staged ~/.zshrc
$ dw values wire ~/.zshrc API_KEY
Already pending #1: Wire API_KEY into ~/.zshrc
next: dw pending apply 1
```

The staged file holds the plain value until the wire item is applied. Apply it
before you run `dw sync`. `dw values wire ... --dry-run` previews the change.

- An encrypted file is stored entirely encrypted, such as a private SSH key.
  `dw encrypt ~/.ssh/id_ed25519` makes it one. Viewing or applying it needs an
  unlock. If the file was committed before, the preview warns that earlier commits
  still contain its plain text; encrypting does not rewrite history.

`dw values list` shows secrets masked as `••••••`, and the files that use them.

## Lock, unlock and the session

`dw vault unlock` asks for the passphrase and starts an unlock session on this
machine. The default is 15 minutes. `dw vault lock` ends it, and `dw vault status`
shows where you are:

```
$ dw vault unlock
Vault passphrase: 
Vault: unlocked (15m left)
$ dw vault lock
Vault locked.
```

A wrong passphrase gives `error: wrong passphrase` and exit 1. `dw vault passwd`
changes the passphrase; `dw status` shows `Vault: locked` or `Vault: unlocked (15m
left)`. After `passwd` or `recover`, run `dw sync`: the change is only staged until
then, and another machine that clones before it still needs the old passphrase.

## What sync does with a locked vault

While the vault is locked dotwarden cannot tell whether a vault file changed, so it
keeps a check of each one. `dw sync` asks for the vault only when a vault file
changed, here or in an incoming change. Otherwise it does not ask and does not skip
anything:

```
$ dw sync
Sync laptop (main with origin):
  pull    origin has nothing new
  stage   ~/.gitconfig
  commit  sync from laptop: 1 changed, 0 new (~/.gitconfig)
  push    1 commit(s) of main to origin
Commit 1 file and push to origin? [Y/n] y
```

When a vault file changed, a terminal sync names it and asks for the passphrase,
up to three times. An empty answer skips those files:

```
$ dw sync
~/.zshrc need the vault, which is locked.
Going on without them: they are skipped and sync exits 4.
Sync laptop (main with origin):
  pull    origin has nothing new
  stage   ~/.gitconfig
  skipped ~/.zshrc: needs the vault, which is locked — run `dw vault unlock`
  commit  sync from laptop: 1 changed, 0 new (~/.gitconfig)
  push    1 commit(s) of main to origin
```

The rest is committed and pushed, and the command ends with exit 4 and
`Run dw vault unlock, then dw sync again`. Without a terminal, and for an agent, sync
does not ask: it skips the same files, lists them and exits 4. Unlock, then run
`dw sync` again.

## A new machine

`dw clone` brings the vault with the repository but does not ask for the passphrase.
`dw status` then says `Vault locked: 2 need the vault and are not checked` and
suggests `dw vault unlock`. If you run `dw sync` instead, it asks:

```
$ dw sync
~/.ssh/id_ed25519, ~/.zshrc need the vault, which is locked.
Vault passphrase (empty skips those files): 
Vault unlocked.
Sync desktop (main with origin):
  pull    origin has nothing new
  apply   ~/.gitconfig (replaces a file dotwarden never wrote here)
  apply   ~/.ssh/id_ed25519
  apply   ~/.zshrc (replaces a file dotwarden never wrote here)
Apply 3 incoming files? [Y/n] y
```

## Losing the passphrase

Use the recovery code. `dw vault recover` asks for the code and a new passphrase,
and unlocks the vault:

```
$ dw vault recover
Recovery code: 
New passphrase: 
Repeat the passphrase: 
new passphrase set from the recovery code; vault unlocked
```

Then run `dw sync` so the other machines learn the new passphrase. I found no other
way in; without the passphrase and the recovery code the secrets cannot be read.
An archive (`dw archive export`) is encrypted too.

## The honest boundary

The vault protects the repository at rest and on the remote. Secret values are
encrypted there, in the working copy, in every clone and in every commit made after
they moved into the vault. Someone who gets your remote or a copy of the repository
sees secret names, variables, the machine registry and file names, but not values.

It does not protect:

- A process running as you while the vault is unlocked. It can read what you can,
  including an unlock session on this machine. Lock the vault when you are done.
  The agent rules in the README guard against mistakes, not against such a process.
- Files already written into your home directory. `~/.ssh/id_ed25519` is encrypted
  in the repository and a plain file in your home directory.
- History from before a file moved into the vault.
- Secrets dotwarden did not recognise. It matches known patterns, so check your
  files before the first push.

**Public remotes are refused.** Because the repository carries secret names and the
machine registry, `dw remote add` checks the remote and refuses a public one with
exit 6:

```
$ dw remote add backup git@github.com:you/dotfiles.git
error: git@github.com:you/dotfiles.git is public: secret names, variables and the machine registry would be readable by anyone. Use a private repository
```

github.com, gitlab.com, codeberg.org and bitbucket.org are probed anonymously over
HTTPS. For other hosts you confirm in a terminal that the repository is private, and
the answer is remembered for that URL. This output came from a stand-in for the
network probe that answered "public".
