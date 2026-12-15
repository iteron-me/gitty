# Gitty Project Instructions

## Repository & Git Account Rules

- **GitHub Repository**: `https://github.com/iteron-me/gitty`
- **Local SSH Remote**: `git@github-iteron-me:iteron-me/gitty.git` (uses the `Host github-iteron-me` alias in `~/.ssh/config`)
- **Required Repo-Local Git Identity** (NEVER modify global `~/.gitconfig`):
  - `user.name = iteron-me`
  - `user.email = iteron.me@gmail.com`
- Before any commit or push, verify `git config --local user.name` is `iteron-me` and `git remote get-url origin` uses `github-iteron-me:iteron-me/gitty.git`.

## Build & Verification Commands

Make sure Cargo is on `PATH` (`export PATH="$HOME/.cargo/bin:$PATH"`):

- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- Test: `cargo test --workspace`
- Build local `.app`: `./scripts/bundle_macos.sh`
- Install locally (`/Applications/Gitty.app` + `~/.local/bin/gitty`): `./scripts/install.sh`
- Build local `.dmg`: `./scripts/create_dmg.sh --build`

## Release Workflow ("发布 xxx 版本")

Whenever the user asks to release a version (for example: **"发布 v0.1.0 版本"**, **"发布 0.2.0 版本"**, **"发个 v0.1.1"**):

1. **Normalize the version**:
   - Strip any leading `v` for SemVer (`VERSION`, e.g. `0.1.0`) and prefix `v` for the Git tag (`TAG`, e.g. `v0.1.0`).
   - Confirm `VERSION` is valid SemVer (`X.Y.Z` or `X.Y.Z-prerelease`).
2. **Pre-flight checks**:
   - Confirm current branch is `main` and working tree is clean (`git status --porcelain`). If there are uncommitted changes that belong to the release, ask or commit them cleanly first (do not silently discard user edits).
   - Confirm repo-local git identity is `iteron-me` / `iteron.me@gmail.com` and `origin` is `git@github-iteron-me:iteron-me/gitty.git`.
   - Confirm `TAG` does not already exist locally (`git tag -l "$TAG"`) or on remote (`git ls-remote --tags origin "refs/tags/$TAG"`).
   - Fetch/sync with `origin/main` (`git fetch origin --tags`) to avoid non-fast-forward push failures.
3. **Execute release** (preferred: run `./scripts/release.sh <VERSION>`, which automates steps 3a–3d):
   - **3a. Version bump**: Update `[workspace.package] version = "<VERSION>"` in root `Cargo.toml` (all workspace crates inherit `version.workspace = true`, and `scripts/bundle_macos.sh` reads `CFBundleShortVersionString` dynamically from `Cargo.toml` / `VERSION`).
   - **3b. Quality gate**: Run `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` (also refreshes `Cargo.lock`). Abort on any warning or test failure.
   - **3c. Release commit & annotated tag**:
     - If `Cargo.toml` / `Cargo.lock` changed, commit with `chore(release): <TAG>`.
     - Create annotated tag: `git tag -a <TAG> -m "Release <TAG>"`.
   - **3d. Push**:
     - `git push origin main`
     - `git push origin <TAG>`
4. **CI & Release Verification**:
   - Pushing `v*` automatically triggers `.github/workflows/release.yml` on GitHub Actions (`macos-15` + `windows-latest`), which runs `cargo test --workspace`, packages `Gitty-<TAG>-macos-arm64.dmg`, `Gitty-<TAG>-windows-x64-setup.exe`, `Gitty-<TAG>-windows-x64-portable.zip` + `.sha256`, and publishes them to the GitHub Release.
   - Report the pushed commit SHA, tag name, and direct links:
     - Actions: `https://github.com/iteron-me/gitty/actions`
     - Release: `https://github.com/iteron-me/gitty/releases/tag/<TAG>`
   - *(Optional)* If the user also wants the local machine updated, run `./scripts/bundle_macos.sh && ./scripts/install.sh`.
