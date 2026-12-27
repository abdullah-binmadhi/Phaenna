#!/usr/bin/env bash
# Phaenna Universal All-In-One Installer (macOS & Linux)
# Installs: mpv, yt-dlp, deno (YouTube JS solver), ffmpeg, GPU terminal (Kitty if none),
#           and Phaenna (prebuilt release binary with SHA256 verification, or --from-source).
# Note: Google Sign-In uses your existing browser (Chrome/Firefox/Brave/Zen/Edge/Flatpak)
#       or built-in macOS WebKit — no 600 MB Chromium download required.
set -euo pipefail

REPO_SLUG="abdullah-binmadhi/Phaenna"
REPO_URL="https://github.com/${REPO_SLUG}.git"
RELEASE_BASE="https://github.com/${REPO_SLUG}/releases/latest/download"
SRC_DIR="${PHAENNA_SRC_DIR:-$HOME/.local/share/phaenna-src}"
BIN_DIR="${PHAENNA_BIN_DIR:-$HOME/.local/bin}"
FROM_SOURCE=0
TERMINAL_CHOICE="auto" # auto | ghostty | kitty | none

while [ $# -gt 0 ]; do
  case "$1" in
    --from-source) FROM_SOURCE=1 ;;
    --no-terminal|--update) TERMINAL_CHOICE="none" ;;
    --terminal)
      shift
      TERMINAL_CHOICE="${1:-auto}"
      ;;
    --terminal=*)
      TERMINAL_CHOICE="${1#*=}"
      ;;
    -h|--help)
      cat <<'EOF'
Usage: install.sh [--terminal ghostty|kitty] [--no-terminal] [--from-source]
  --terminal ghostty   Install Ghostty terminal alongside Phaenna and media tools.
  --terminal kitty     Install Kitty terminal alongside Phaenna and media tools.
  --no-terminal        Update/install Phaenna + mpv/yt-dlp/deno/ffmpeg only (skip terminal).
  --from-source        Compile Phaenna from source via Cargo instead of downloading prebuilt binary.
EOF
      exit 0
      ;;
  esac
  shift
done

log() { printf "\n[phaenna-setup] %s\n" "$*"; }
warn() { printf "\n[phaenna-setup] WARNING: %s\n" "$*" >&2; }

run_privileged() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    sudo "$@"
  elif command -v doas >/dev/null 2>&1; then
    doas "$@"
  else
    warn "Root privileges are required for: $*"
    return 1
  fi
}

has_gpu_terminal() {
  command -v kitty >/dev/null 2>&1 \
    || command -v wezterm >/dev/null 2>&1 \
    || command -v ghostty >/dev/null 2>&1 \
    || { [ "$(uname -s)" = "Darwin" ] && { [ -d "/Applications/kitty.app" ] || [ -d "/Applications/WezTerm.app" ] || [ -d "/Applications/Ghostty.app" ]; }; }
}

has_supported_signin_browser() {
  local b
  for b in \
    google-chrome google-chrome-stable \
    brave brave-browser \
    microsoft-edge microsoft-edge-stable \
    vivaldi vivaldi-stable \
    opera \
    chromium chromium-browser ungoogled-chromium qutebrowser \
    firefox firefox-esr \
    zen-browser zen zen-bin \
    librewolf floorp waterfox; do
    if command -v "$b" >/dev/null 2>&1; then
      return 0
    fi
  done
  if [ "$(uname -s)" = "Darwin" ]; then
    for b in \
      "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
      "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser" \
      "/Applications/Chromium.app/Contents/MacOS/Chromium" \
      "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" \
      "/Applications/Firefox.app/Contents/MacOS/firefox" \
      "/Applications/Zen Browser.app/Contents/MacOS/zen" \
      "/Applications/Safari.app/Contents/MacOS/Safari" \
      "/System/Applications/Safari.app/Contents/MacOS/Safari"; do
      [ -x "$b" ] && return 0
    done
  else
    local fp_id
    for fp_id in \
      org.mozilla.firefox \
      app.zen_browser.zen \
      com.brave.Browser \
      com.google.Chrome \
      com.vivaldi.Vivaldi \
      com.microsoft.Edge \
      io.gitlab.librewolf-community \
      one.ablaze.floorp; do
      if [ -x "/var/lib/flatpak/exports/bin/$fp_id" ] || [ -x "$HOME/.local/share/flatpak/exports/bin/$fp_id" ]; then
        return 0
      fi
    done
  fi
  return 1
}

report_linux_signin_browser_status() {
  if has_supported_signin_browser; then
    log "Detected existing browser for [L] Google Sign-In (skipped ~600 MB Chromium download)."
  else
    log "Skipped ~600 MB Chromium download. For [L] Google Sign-In, Phaenna uses any Chrome/Firefox/Brave/Zen/Edge browser you install, or Tab [3] Cookie Import."
  fi
}

ensure_deno_fallback() {
  if command -v deno >/dev/null 2>&1 || [ -x "$HOME/.deno/bin/deno" ]; then
    mkdir -p "$BIN_DIR"
    if [ -x "$HOME/.deno/bin/deno" ] && [ ! -e "$BIN_DIR/deno" ]; then
      ln -sf "$HOME/.deno/bin/deno" "$BIN_DIR/deno"
    fi
    return 0
  fi
  log "Installing Deno runtime (required by yt-dlp for YouTube extraction)..."
  curl -fsSL https://deno.land/install.sh | DENO_INSTALL="$HOME/.deno" sh -s -- -y >/dev/null 2>&1 || true
  if [ -x "$HOME/.deno/bin/deno" ]; then
    mkdir -p "$BIN_DIR"
    ln -sf "$HOME/.deno/bin/deno" "$BIN_DIR/deno"
  else
    warn "Could not auto-install deno. Install deno manually if YouTube playback reports JS challenge errors."
  fi
}

ensure_latest_ytdlp_local() {
  mkdir -p "$BIN_DIR"
  if ! command -v yt-dlp >/dev/null 2>&1; then
    log "Installing latest standalone yt-dlp to $BIN_DIR/yt-dlp..."
    curl -fsSL https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp -o "$BIN_DIR/yt-dlp"
    chmod a+rx "$BIN_DIR/yt-dlp"
  fi
}

install_macos() {
  if ! command -v brew >/dev/null 2>&1; then
    log "Installing Homebrew..."
    NONINTERACTIVE=1 /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
    if [ -x /opt/homebrew/bin/brew ]; then
      eval "$(/opt/homebrew/bin/brew shellenv)"
    elif [ -x /usr/local/bin/brew ]; then
      eval "$(/usr/local/bin/brew shellenv)"
    fi
  fi

  log "Installing media stack (mpv, yt-dlp, deno, ffmpeg, git)..."
  brew install mpv yt-dlp deno ffmpeg git || true

  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    log "Installing Ghostty GPU terminal..."
    brew install --cask ghostty || warn "Optional cask 'ghostty' skipped."
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    log "Installing Kitty GPU terminal..."
    brew install --cask kitty || warn "Optional cask 'kitty' skipped."
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    log "Installing Kitty GPU terminal..."
    brew install --cask kitty || warn "Optional cask 'kitty' skipped."
  fi
  log "Google Sign-In ready (uses your existing browser or built-in macOS WebKit — no Chromium needed)."
}

install_arch() {
  log "Detected Arch-based Linux (pacman)..."
  local pkgs=(mpv yt-dlp deno ffmpeg git curl unzip)
  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    pkgs+=(ghostty)
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    pkgs+=(kitty)
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    pkgs+=(kitty)
  fi
  local missing_pkgs=()
  local p
  for p in "${pkgs[@]}"; do
    # Use -T so AUR/virtual providers (e.g. mpv-git, ffmpeg-full) satisfy the check without conflict.
    if ! pacman -T "$p" >/dev/null 2>&1; then
      missing_pkgs+=("$p")
    fi
  done

  local mpv_healthy=0
  if command -v mpv >/dev/null 2>&1 && mpv --version >/dev/null 2>&1; then
    mpv_healthy=1
  fi

  if [ "${#missing_pkgs[@]}" -gt 0 ]; then
    # Always use -Syu on Arch to avoid partial-upgrade SONAME mismatches (e.g. libx265.so.*).
    run_privileged pacman -Syu --needed --noconfirm "${missing_pkgs[@]}"
    # Optional tiny VA-API probe utility so Phaenna detects hardware decode profiles accurately.
    if ! pacman -T libva-utils >/dev/null 2>&1; then
      run_privileged pacman -S --needed --noconfirm libva-utils >/dev/null 2>&1 || true
    fi
  elif [ "$mpv_healthy" -eq 0 ]; then
    # Full upgrade without forcing repo mpv/ffmpeg over user-chosen AUR providers.
    run_privileged pacman -Syu --noconfirm
  else
    log "Arch media packages are already installed and healthy."
  fi
}

install_debian_ubuntu() {
  log "Detected Debian/Ubuntu-based Linux (apt)..."
  local pkgs=(mpv ffmpeg git curl ca-certificates unzip python3)
  if [ "$TERMINAL_CHOICE" = "kitty" ]; then
    pkgs+=(kitty)
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    pkgs+=(kitty)
  fi
  run_privileged apt-get update
  run_privileged apt-get install -y "${pkgs[@]}"
  # Optional tiny VA-API probe utility so Phaenna detects hardware decode profiles accurately.
  run_privileged apt-get install -y vainfo >/dev/null 2>&1 || true

  if [ "$TERMINAL_CHOICE" = "ghostty" ] && ! command -v ghostty >/dev/null 2>&1; then
    log "Installing Ghostty..."
    run_privileged apt-get install -y ghostty 2>/dev/null || \
      warn "Ghostty is not in your default apt repo — install it from https://ghostty.org/docs/install/binary (or run with --terminal kitty)."
  fi

  ensure_latest_ytdlp_local
  ensure_deno_fallback
}

install_fedora() {
  log "Detected Fedora/RHEL-based Linux (dnf)..."
  local fver
  fver="$(rpm -E %fedora 2>/dev/null || echo '')"
  case "$fver" in
    ''|*[!0-9]*) fver="" ;;
  esac
  if [ -n "$fver" ]; then
    run_privileged dnf install -y \
      "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-${fver}.noarch.rpm" \
      "https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-${fver}.noarch.rpm" || true
  fi
  run_privileged dnf install -y mpv yt-dlp ffmpeg git curl unzip
  # Optional tiny VA-API probe utility so Phaenna detects hardware decode profiles accurately.
  run_privileged dnf install -y libva-utils >/dev/null 2>&1 || true
  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    run_privileged dnf install -y ghostty 2>/dev/null || \
      warn "Ghostty is not in your default Fedora repo — install it from https://ghostty.org/docs/install/binary (or run with --terminal kitty)."
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    run_privileged dnf install -y kitty || warn "Could not install Kitty via dnf."
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    run_privileged dnf install -y kitty || true
  fi
  ensure_deno_fallback
}

install_opensuse() {
  log "Detected openSUSE Linux (zypper)..."
  run_privileged zypper --non-interactive install mpv yt-dlp ffmpeg git curl unzip
  # Optional tiny VA-API probe utility so Phaenna detects hardware decode profiles accurately.
  run_privileged zypper --non-interactive install libva-utils >/dev/null 2>&1 || true
  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    run_privileged zypper --non-interactive install ghostty 2>/dev/null || \
      warn "Ghostty is not in your default openSUSE repo — install it from https://ghostty.org/docs/install/binary (or run with --terminal kitty)."
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    run_privileged zypper --non-interactive install kitty || warn "Could not install Kitty via zypper."
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    run_privileged zypper --non-interactive install kitty || true
  fi
  ensure_deno_fallback
}

install_nix() {
  log "Detected Nix environment (nix profile)..."
  local pkgs=(nixpkgs#mpv nixpkgs#yt-dlp nixpkgs#deno nixpkgs#ffmpeg nixpkgs#git)
  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    pkgs+=(nixpkgs#ghostty)
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    pkgs+=(nixpkgs#kitty)
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    pkgs+=(nixpkgs#kitty)
  fi
  nix --extra-experimental-features "nix-command flakes" profile install "${pkgs[@]}"
}

install_alpine() {
  log "Detected Alpine Linux (apk)..."
  run_privileged apk add --no-cache mpv yt-dlp ffmpeg git curl unzip
  # Optional tiny VA-API probe utility so Phaenna detects hardware decode profiles accurately.
  run_privileged apk add --no-cache libva-utils >/dev/null 2>&1 || true
  if [ "$TERMINAL_CHOICE" = "ghostty" ]; then
    run_privileged apk add --no-cache ghostty 2>/dev/null || \
      warn "Ghostty is not in your default Alpine repo — install it manually or run with --terminal kitty."
  elif [ "$TERMINAL_CHOICE" = "kitty" ]; then
    run_privileged apk add --no-cache kitty || warn "Could not install Kitty via apk."
  elif [ "$TERMINAL_CHOICE" = "auto" ] && ! has_gpu_terminal; then
    run_privileged apk add --no-cache kitty || true
  fi
  ensure_deno_fallback
}

ensure_bin_dir_in_shell_rc() {
  case ":$PATH:" in
    *":$BIN_DIR:"*) return 0 ;;
  esac
  local rc_line="export PATH=\"$BIN_DIR:\$PATH\""
  local rc_file
  for rc_file in "$HOME/.zshrc" "$HOME/.bashrc"; do
    if [ -f "$rc_file" ]; then
      if ! grep -Fq "$BIN_DIR" "$rc_file" 2>/dev/null; then
        printf '\n# Added by Phaenna installer\n%s\n' "$rc_line" >> "$rc_file"
      fi
    fi
  done
  if [ "$(uname -s)" = "Darwin" ] && [ ! -f "$HOME/.zshrc" ]; then
    printf '# Added by Phaenna installer\n%s\n' "$rc_line" >> "$HOME/.zshrc"
  fi
  if [ -d "$HOME/.config/fish" ]; then
    local fish_cfg="$HOME/.config/fish/config.fish"
    if ! grep -Fq "$BIN_DIR" "$fish_cfg" 2>/dev/null; then
      printf '\n# Added by Phaenna installer\nfish_add_path "%s"\n' "$BIN_DIR" >> "$fish_cfg"
    fi
  fi
}

install_build_deps_for_source() {
  local os_name="$1"
  if [ "$os_name" = "Linux" ]; then
    if command -v pacman >/dev/null 2>&1; then
      # Avoid installing pacman's `rust` package, which conflicts with `rustup`.
      run_privileged pacman -S --needed --noconfirm base-devel
    elif command -v apt-get >/dev/null 2>&1; then
      run_privileged apt-get install -y build-essential pkg-config libsqlite3-dev libssl-dev
    elif command -v dnf >/dev/null 2>&1; then
      run_privileged dnf install -y gcc openssl-devel sqlite-devel
    elif command -v zypper >/dev/null 2>&1; then
      run_privileged zypper --non-interactive install gcc sqlite3-devel libopenssl-devel
    elif command -v apk >/dev/null 2>&1; then
      run_privileged apk add --no-cache build-base sqlite-dev openssl-dev
    fi
  fi
  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    log "Installing Rust toolchain via rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
}

detect_release_asset() {
  local os_name="$1" arch_name="$2"
  case "${os_name}:${arch_name}" in
    Darwin:arm64|Darwin:aarch64) echo "phaenna-macos-aarch64" ;;
    Darwin:x86_64)               echo "phaenna-macos-x86_64" ;;
    Linux:x86_64|Linux:amd64)    echo "phaenna-linux-x86_64" ;;
    Linux:aarch64|Linux:arm64)   echo "phaenna-linux-aarch64" ;;
    *)                           echo "" ;;
  esac
}

verify_sha256_file() {
  local file_path="$1" expected="$2" actual=""
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$file_path" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file_path" | awk '{print $1}')"
  else
    return 0
  fi
  [ "$actual" = "$expected" ]
}

install_prebuilt_binary() {
  local os_name="$1" arch_name="$2" asset tmp_dir bin_tmp sums_tmp expected_sha
  asset="$(detect_release_asset "$os_name" "$arch_name")"
  [ -n "$asset" ] || return 1

  tmp_dir="$(mktemp -d)"
  bin_tmp="$tmp_dir/$asset"
  sums_tmp="$tmp_dir/SHA256SUMS.txt"

  log "Downloading prebuilt release binary ($asset)..."
  if ! curl -fsSL "${RELEASE_BASE}/${asset}" -o "$bin_tmp"; then
    rm -rf "$tmp_dir"
    return 1
  fi
  if curl -fsSL "${RELEASE_BASE}/SHA256SUMS.txt" -o "$sums_tmp"; then
    expected_sha="$(grep " ${asset}\$" "$sums_tmp" | awk '{print $1}' | head -n1 || true)"
    if [ -n "$expected_sha" ] && ! verify_sha256_file "$bin_tmp" "$expected_sha"; then
      warn "Checksum mismatch on $asset; falling back to source build."
      rm -rf "$tmp_dir"
      return 1
    fi
  fi

  mkdir -p "$BIN_DIR"
  install -m 0755 "$bin_tmp" "$BIN_DIR/phaenna"
  rm -rf "$tmp_dir"

  if [ "$os_name" = "Darwin" ] && [ -f "$BIN_DIR/phaenna" ]; then
    codesign -s - -f "$BIN_DIR/phaenna" >/dev/null 2>&1 || true
  fi
  return 0
}

install_from_source() {
  local os_name="$1"
  install_build_deps_for_source "$os_name"

  local build_dir=""
  if [ -f "./Cargo.toml" ] && grep -q 'name = "phaenna"' ./Cargo.toml 2>/dev/null; then
    build_dir="$(pwd)"
    log "Building Phaenna from local checkout ($build_dir)..."
  else
    log "Fetching Phaenna source into $SRC_DIR..."
    if [ -d "$SRC_DIR/.git" ]; then
      git -C "$SRC_DIR" fetch --all --prune
      git -C "$SRC_DIR" pull --ff-only
    else
      mkdir -p "$(dirname "$SRC_DIR")"
      git clone "$REPO_URL" "$SRC_DIR"
    fi
    build_dir="$SRC_DIR"
  fi

  cargo install --path "$build_dir" --force
  local cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin/phaenna"
  mkdir -p "$BIN_DIR"
  ln -sf "$cargo_bin" "$BIN_DIR/phaenna"
  if [ "$os_name" = "Darwin" ] && [ -f "$cargo_bin" ]; then
    codesign -s - -f "$cargo_bin" >/dev/null 2>&1 || true
  fi
}

main() {
  local os_name arch_name
  os_name="$(uname -s)"
  arch_name="$(uname -m)"

  case "$os_name" in
    Darwin) install_macos ;;
    Linux)
      if [ -f /etc/NIXOS ] || command -v nixos-version >/dev/null 2>&1; then
        install_nix
      elif command -v pacman >/dev/null 2>&1; then
        install_arch
      elif command -v apt-get >/dev/null 2>&1; then
        install_debian_ubuntu
      elif command -v dnf >/dev/null 2>&1; then
        install_fedora
      elif command -v zypper >/dev/null 2>&1; then
        install_opensuse
      elif command -v apk >/dev/null 2>&1; then
        install_alpine
      elif command -v nix >/dev/null 2>&1; then
        install_nix
      else
        warn "Unrecognized Linux package manager. Ensure kitty/wezterm, mpv, yt-dlp, deno, and ffmpeg are installed."
      fi
      report_linux_signin_browser_status
      ;;
    *)
      warn "Unsupported OS '$os_name' for install.sh (use install.ps1 on Windows)."
      exit 1
      ;;
  esac

  export PATH="$BIN_DIR:$HOME/.deno/bin:$HOME/.cargo/bin:$PATH"

  if [ "$FROM_SOURCE" -eq 1 ] || { [ -f "./Cargo.toml" ] && grep -q 'name = "phaenna"' ./Cargo.toml 2>/dev/null; }; then
    install_from_source "$os_name"
  elif ! install_prebuilt_binary "$os_name" "$arch_name"; then
    warn "Prebuilt binary unavailable for ${os_name}/${arch_name}; building from source..."
    install_from_source "$os_name"
  fi

  ensure_bin_dir_in_shell_rc

  log "Verifying installation with phaenna doctor..."
  "$BIN_DIR/phaenna" doctor || true

  if command -v mpv >/dev/null 2>&1; then
    local mpv_err=""
    if ! mpv_err="$(mpv --version 2>&1 >/dev/null)"; then
      local mpv_first="${mpv_err%%$'\n'*}"
      warn "System mpv failed to start${mpv_first:+: $mpv_first}"
      warn "This is usually a broken/mismatched system library (e.g. libx265.so.*). On Arch run 'sudo pacman -Syu' (and rebuild AUR mpv/ffmpeg if used); on other distros update or reinstall mpv and ffmpeg."
    fi
  fi

  cat <<EOF

Installation complete!
Binary installed at: $BIN_DIR/phaenna
Recommended launch: open Ghostty, Kitty, or WezTerm and run:
  phaenna
EOF
}

main "$@"
