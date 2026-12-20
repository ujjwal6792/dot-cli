# Releasing Dotwarden

How a release is built, how to cut `v1.0.0-rc.1`, and the owner's checklist for
making `dot-cli` public (spec §2, ticket T15). Nothing here has been run; each
command is for the owner to run by hand.

## What a release is

Pushing a `v*` tag runs `.github/workflows/release.yml`:

1. **check** (macOS 14 and Ubuntu 22.04): the tag must equal `v` + the
   `version` in `Cargo.toml`; then `scripts/fetch-tools`, `cargo fmt --check`,
   `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`,
   and shellcheck over the scripts (Ubuntu).
2. **bundle**: `scripts/bundle` builds `dotwarden-<version>-<platform>.tar.gz`
   (binary, `dw` link, libexec tools, licences with THIRD-PARTY, man pages,
   completions, `SHA256SUMS` manifest) for `darwin-arm64` on every tag and
   `linux-amd64` on prerelease (`-rc`) tags only, until v1.1. `linux-arm64` stays
   pinned but unpublished.
3. **release**: fills in `install.sh` (`@VERSION@` is the tag's version,
   `@PRERELEASE@` the newest `-rc` tag, which stable installs offer to Linux
   users), writes the release `SHA256SUMS`, and creates the GitHub Release
   (marked prerelease for `-rc` tags) with the archives, `install.sh` and
   `SHA256SUMS`.

`install.sh` and `dw self-update` both download `SHA256SUMS`, check the archive
against it, then check every file against the bundle's own manifest before
anything is switched.

## The release SHA256SUMS in CI

The release job writes it in the step "install.sh and SHA256SUMS":

```sh
cd dist
sha256sum -- *.tar.gz install.sh > SHA256SUMS
```

It lists every archive and the filled-in `install.sh`, in `sha256sum` format
(`<hex>  <name>`), which is what `install.sh` and `self-update` look names up
in. A new asset only needs to be in `dist/` before this step to be listed. To
check a published release by hand:

```sh
dir=$(mktemp -d) && gh release download v1.0.0-rc.1 -R ujjwal6792/dot-cli -D "$dir"
(cd "$dir" && shasum -a 256 -c SHA256SUMS)
```

## Cutting v1.0.0-rc.1

The tag must match `Cargo.toml`, so the rc commit sets the version to
`1.0.0-rc.1` (the binary then reports the version the bundle is named after).

1. Merge `t15` into `v2` and update:

   ```sh
   git switch v2 && git pull --ff-only
   git merge --ff-only t15
   ```

2. Set the version and refresh the lock file:

   ```sh
   sed -i '' 's/^version = "1.0.0"$/version = "1.0.0-rc.1"/' Cargo.toml
   cargo build -q
   git diff --stat   # Cargo.toml and Cargo.lock only
   ```

3. Check locally (the suite takes over 10 minutes):

   ```sh
   cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test -q
   shellcheck -s sh -e SC1007 scripts/install.sh scripts/bundle scripts/fetch-tools scripts/gen-share
   ```

4. Commit, tag and push the branch and the tag:

   ```sh
   git commit -am "Release 1.0.0-rc.1"
   git tag -a v1.0.0-rc.1 -m "Dotwarden 1.0.0-rc.1"
   git push origin v2 v1.0.0-rc.1
   gh run watch -R ujjwal6792/dot-cli
   gh release view v1.0.0-rc.1 -R ujjwal6792/dot-cli
   ```

5. Install it. While the repository is private, `curl` cannot download release
   assets, so install from the downloaded release directory (see the previous
   section for `$dir`):

   ```sh
   DOTWARDEN_DOWNLOAD_URL="file://$dir" sh "$dir/install.sh"
   dw --version && dw doctor
   ```

   Once the repository is public:

   ```sh
   curl -fsSL https://github.com/ujjwal6792/dot-cli/releases/download/v1.0.0-rc.1/install.sh | sh
   ```

A later rc repeats this with `1.0.0-rc.2`; the stable release sets
`version = "1.0.0"` and tags `v1.0.0`. If a tag's run fails, delete the tag
(`git push origin :refs/tags/v1.0.0-rc.1 && git tag -d v1.0.0-rc.1`), fix, and
tag the next rc rather than reusing the name.

## Going public (owner checklist)

`origin/main` is v1's tip; `origin/v2` holds Dotwarden 2. The v1 tags (`v0.x`)
and their releases stay; `dw self-update` ignores them (lower versions, other
asset names).

1. History audit: done (no secrets or dotfiles; the v1 commits' personal e-mail
   is accepted).
2. Skim pull request and issue text, and the Actions logs:

   ```sh
   gh pr list -R ujjwal6792/dot-cli --state all --limit 500 --json number,title,body | less
   gh issue list -R ujjwal6792/dot-cli --state all --limit 500 --json number,title,body | less
   gh run list -R ujjwal6792/dot-cli --limit 200
   gh run view RUN_ID -R ujjwal6792/dot-cli --log | grep -inE 'token|secret|passw|BEGIN .*KEY'
   gh run delete RUN_ID -R ujjwal6792/dot-cli   # for any run whose log should go
   ```

3. Tag v1's tip `v1-final`:

   ```sh
   git fetch origin
   git tag -a v1-final origin/main -m "Last commit of Dotwarden v1"
   git push origin v1-final
   ```

4. Make `v2` the new `main`. This replaces `main`'s history with `v2`'s (v1
   stays reachable through `v1-final`), and deleting `v2` closes every open pull
   request against it. Each lease refuses if its branch moved since the fetch;
   lift branch protection on `main` first if it forbids force pushes:

   ```sh
   git fetch origin
   git log --oneline origin/v2..v2; git log --oneline origin/main..main
   # both empty: the local branches hold nothing the remote lacks
   git push --force-with-lease=main:"$(git rev-parse origin/main)" origin origin/v2:refs/heads/main
   git push --force-with-lease=v2:"$(git rev-parse origin/v2)" origin :v2
   git switch -C main origin/main
   git branch -d v2
   ```

5. Make `dot-cli` public:

   ```sh
   gh repo edit ujjwal6792/dot-cli --visibility public --accept-visibility-change-consequences
   ```

6. After the dogfooding gate, cut `v1.0.0` as above with `version = "1.0.0"`
   (stable: macOS arm64 only) and check the public install:

   ```sh
   curl -fsSL https://github.com/ujjwal6792/dot-cli/releases/download/v1.0.0/install.sh | sh
   dw self-update --check
   ```
