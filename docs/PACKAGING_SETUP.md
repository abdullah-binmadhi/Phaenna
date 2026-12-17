# Maintainer Guide: Multi-Repository Release & Packaging Setup

Phaenna's release workflow (`.github/workflows/release.yml`) handles **two** release tracks automatically:

1. **Rolling builds (push to `main`):** Updates the `v<version>-rolling` GitHub Release with fresh binaries for standalone in-app self-updaters. Does **not** touch external package repositories.
2. **Immutable SemVer releases (push tag `vX.Y.Z`):**
   - Verifies that the Git tag `vX.Y.Z` matches `version = "X.Y.Z"` in `Cargo.toml`.
   - Builds all 5 native binaries, `.deb` (`amd64`, `arm64`), `.rpm` (`x86_64`, `aarch64`), and `SHA256SUMS.txt`.
   - Publishes the immutable GitHub Release `vX.Y.Z`.
   - Automatically triggers 5 independent publisher jobs in parallel (**crates.io**, **AUR**, **Homebrew Tap**, **APT GitHub Pages**, and **Windows Scoop**).

Each external publisher job is **gracefully secret-gated**: if you have not added its secret yet, that job prints a notice and skips cleanly without failing the release.

---

## How to Cut a Release

```bash
# 1. Ensure Cargo.toml version matches the release (e.g. 2.8.0) and Cargo.lock is updated
cargo test

# 2. Commit and push to main
git push origin main

# 3. Tag and push the clean SemVer tag to trigger all package publishers
git tag -a v2.8.0 -m "Release v2.8.0"
git push origin v2.8.0
```

---

## One-Time Setup for Each Package Repository

Add secrets under **GitHub Repo → Settings → Secrets and variables → Actions**.

### 1. Windows Scoop (`bucket/phaenna.json`) — Ready Immediately
- **Required secrets:** None! Uses the built-in `GITHUB_TOKEN`.
- On every `vX.Y.Z` tag, CI updates `bucket/phaenna.json` on `main` with `[skip ci]`.
- Users install via:
  ```powershell
  scoop bucket add phaenna https://github.com/abdullah-binmadhi/Phaenna
  scoop install phaenna
  ```

### 2. `crates.io` (+ `cargo-binstall`)
1. Sign in at [crates.io](https://crates.io) with GitHub.
2. Go to **Account Settings → API Tokens → New Token** (scope: `publish-new` + `publish-update`).
3. Add GitHub Actions secret:
   - `CARGO_REGISTRY_TOKEN` = `<your crates.io token>`
4. On the next `vX.Y.Z` tag, `publish-crates` runs `cargo publish --locked`.
   - `cargo binstall phaenna` works automatically via `[package.metadata.binstall]` in `Cargo.toml`.

### 3. AUR (`phaenna-bin` for Arch Linux / `yay` / `paru`)
1. Create or log into your account at [aur.archlinux.org](https://aur.archlinux.org).
2. Generate a dedicated SSH keypair (no passphrase for CI):
   ```bash
   ssh-keygen -t ed25519 -f ~/.ssh/phaenna_aur -N "" -C "phaenna-ci-aur"
   ```
3. Paste `~/.ssh/phaenna_aur.pub` into your AUR **My Account → SSH Public Key** field.
4. Add GitHub Actions secret:
   - `AUR_SSH_PRIVATE_KEY` = contents of `~/.ssh/phaenna_aur`
5. *(Optional)* Add Actions variables if your AUR git identity differs:
   - `AUR_USERNAME` (default: `abdullah-binmadhi`)
   - `AUR_EMAIL` (default: `abdullah-binmadhi@users.noreply.github.com`)
6. On the next `vX.Y.Z` tag, `publish-aur` automatically creates/updates `phaenna-bin` on AUR.

### 4. Homebrew Tap (`abdullah-binmadhi/homebrew-phaenna`)
1. Create a public GitHub repository named **`abdullah-binmadhi/homebrew-phaenna`**.
2. **Option A (Recommended — SSH Deploy Key, never expires):**
   - Generate an Ed25519 keypair, add the public key as a write-enabled Deploy Key on `abdullah-binmadhi/homebrew-phaenna`, and store the private key in secret `HOMEBREW_TAP_SSH_KEY`.
3. **Option B (Fine-grained PAT):**
   - Create a Fine-grained PAT scoped **only** to `abdullah-binmadhi/homebrew-phaenna` with **Contents: Read and write**, and store it in secret `HOMEBREW_TAP_TOKEN`.
4. *(Optional)* To switch tap repo names later (e.g., to an org tap), set Actions variable `HOMEBREW_TAP_REPO`.
5. *(Tip)* Once `Phaenna` crosses 75 GitHub stars, you can also submit the rendered `Formula/phaenna.rb` to official `homebrew-core` so users can run `brew install phaenna` directly!

### 5. Debian / Ubuntu Signed APT Repository (GitHub Pages)
1. Generate a dedicated GPG signing key (no passphrase recommended for CI, or store passphrase in `APT_GPG_PASSPHRASE`):
   ```bash
   gpg --quick-generate-key "Phaenna APT Repository <abdullah-binmadhi@users.noreply.github.com>" rsa4096 sign never
   gpg --list-secret-keys --keyid-format LONG
   gpg --armor --export-secret-keys <KEY_ID>
   ```
2. Add GitHub Actions secret:
   - `APT_GPG_PRIVATE_KEY` = ASCII-armored private key output above
   - *(Optional)* `APT_GPG_PASSPHRASE` = passphrase if you set one
3. After the first `vX.Y.Z` release creates the `gh-pages` branch, enable **Repo Settings → Pages → Source: Deploy from a branch → `gh-pages` / `(root)`**.
4. Users can then install and auto-update via `sudo apt update && sudo apt install phaenna` / `sudo apt upgrade`.
