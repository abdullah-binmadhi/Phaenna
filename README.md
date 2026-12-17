```text
          .   |   .            ____  _   _    _    _____ _   _ _   _    _
       \   \  |  /   /        |  _ \| | | |  / \  | ____| \ | | \ | |  / \
     ---  .-/---\-.  ---      | |_) | |_| | / _ \ |  _| |  \| |  \| | / _ \
          | | * | |           |  __/|  _  |/ ___ \| |___| |\  | |\  |/ ___ \
     ---  '-\---/-'  ---      |_|   |_| |_/_/   \_\_____|_| \_|_| \_/_/   \_\
       /   /  |  \   \
          '   |   '         Fast, Ad-Free YouTube & Music App  |  v2.8
```

**Phaenna** is a fast, lightweight YouTube and YouTube Music app that runs right inside your terminal—with crisp thumbnails, sharper video quality, automatic ad & sponsor skipping, built-in Karaoke mode, and a fraction of the memory a web browser uses.

---

## Demo



https://github.com/user-attachments/assets/5bd339eb-e127-4a01-97a5-e6269d898e5f


---

## Phaenna vs. YouTube in a Web Browser

| Feature | YouTube in a Browser | Phaenna |
| :--- | :--- | :--- |
| **Memory (RAM) Usage** | Heavy (~800 MB – 2.5 GB+ per session) | Featherweight (400 MB while browsing) |
| **App Size** | Full browser engine (500 MB – 1 GB+) | Tiny single app (~15 MB) |
| **Browsing Speed** | Sluggish page reloads & heavy scripts | Instant startup & snappy scrolling |
| **Video Quality** | Often washed out or soft in browsers | Sharper, cleaner 4K playback powered by `mpv` |
| **Audio Quality** | Standard browser audio | Clean, studio-grade audio + 10-band Equalizer |
| **Ads & Sponsors** | Pre-roll ads, mid-roll ads & in-video sponsors | Built-in ad & sponsor auto-skipping |
| **Auto-Dubbed Videos** | Forces awkward AI dubs on foreign videos | Keeps original creator voice by default (1-click toggle) |
| **YouTube Music + Karaoke** | Separate heavy tabs, no Karaoke mode | Built-in Music player + live word-by-word Karaoke |
| **Battery & Heat** | Drains laptop battery quickly | Efficient modes that keep fans quiet & cool |
| **Comments While Watching** | Have to scroll away from the video | Live transparent comment overlay right over the video |
| **Clutter & Tracking** | Popups, banners, trackers & distractions | Clean, transparent, distraction-free interface |

---

## What You Get

- **Sharper, Smoother Video:** Watch YouTube in a dedicated video window with crisp 4K clarity, optional smooth 120Hz motion, Picture-in-Picture floating windows, and a clean **Playback Studio** to adjust picture, audio, subtitles, and stream health live.
- **No Ads or Sponsors:** Automatically skips paid sponsorships, long intros, self-promotions, and end-card clutter—with simple on/off toggles for each category.
- **Original Audio First:** Never get forced into unwanted auto-dubbed audio tracks. Phaenna plays the creator's original voice by default and lets you switch languages anytime.
- **Built-in YouTube Music & Karaoke:** Browse your Music home feed, playlists, albums, and artists with a 10-band Equalizer and 18 sound presets—plus a full-screen **Karaoke Mode** with large, word-by-word synced lyrics and vocal reduction.
- **Right-Click Everything:** Right-click any video, song, album, or sidebar playlist for instant actions—*Play Now*, *Play Next*, *Add to Karaoke*, *Subscribe*, *Not Interested*, *Create / Rename / Delete Playlists*, and more.
- **Live Comments Over Video:** Open full multi-page YouTube comments right over your video, expand replies, translate comments, post replies, and refresh the newest comments anytime.
- **Handy Extras Built In:** Safe Google Sign-In, Watch History & Continue Watching sync, Offline Downloads, 7-Day Upload Calendar, Personal Watch Stats, Mobile Phone Remote (QR code), Smart TV Casting, and hands-free automatic updates.

---

## Installation & Updates

### Which Way Should I Install?

Pick **one** of the two methods below—both give you the exact same Phaenna experience:

| Method | Who Is It For? | How Updates Work |
| :--- | :--- | :--- |
| **[Option 1: All-In-One Installer](#option-1--all-in-one-installer-easiest--recommended-for-most-people)** | **Most people & first-time users.** Installs a sharp modern terminal, video player tools, and Phaenna in one step. | **Automatic inside Phaenna.** Phaenna downloads updates and restarts itself for you—nothing to run. |
| **[Option 2: Package Manager](#option-2--package-managers-for-users-who-prefer-system-updaters)** | **Users who already have a terminal** and prefer installing & updating all their apps together with `brew`, `yay`, `apt`, `scoop`, or `cargo`. | **Automatic with your system updater.** Phaenna updates whenever you update the rest of your computer. |

---

### Option 1 — All-In-One Installer *(Easiest — Recommended for Most People)*

> **Why terminal choice matters:** Standard built-in terminals make video thumbnails and album covers look blurry or pixelated. **Ghostty**, **Kitty**, or **KDE Konsole** (macOS/Linux) and **WezTerm**, **Rio**, or **Windows Terminal** (Windows) give you razor-sharp artwork and smooth scrolling.

#### macOS & Linux

Each command below installs your chosen terminal, the required video/audio tools (`mpv`, `yt-dlp`, `deno`, `ffmpeg`), and Phaenna automatically:

**Install with Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal ghostty
```

**Install with Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal kitty
```

**Already have a terminal you like (Konsole, Ghostty, Kitty, WezTerm)?**
Installs Phaenna and its media tools without touching your terminal:
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --no-terminal
```

#### Windows 10 / 11 (PowerShell)

> **Why this matters:** Classic Windows Command Prompt cannot display sharp video thumbnails. Pick one of these modern terminals for crisp artwork:
> - **WezTerm** — Fast, GPU-powered, sharp thumbnails and rich customization.
> - **Rio** — Ultra-fast modern terminal with crisp artwork (closest Windows sibling to Ghostty/Kitty).
> - **Windows Terminal** — Microsoft's modern terminal with zero setup friction.

**Install with WezTerm:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wezterm
```

**Install with Rio:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal rio
```

**Install with Windows Terminal:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wt
```

**Already have a modern terminal?**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -NoTerminal
```

---

### Option 2 — Package Managers *(For Users Who Prefer System Updaters)*

**Who is this for?** Choose this option if you **already have a terminal** (like Konsole, Kitty, Ghostty, WezTerm, or Windows Terminal) and want your computer's app manager to handle installing, updating, and uninstalling Phaenna alongside all your other apps.

> **Important:** A package manager only updates apps that *it* installed.
> - **Already installed Phaenna using Option 1 above?** You do **not** need a package manager—Phaenna already updates itself automatically!
> - **Want to switch from Option 1 to a package manager?** Delete the old standalone file first (`rm ~/.local/bin/phaenna` on macOS/Linux) so you don't have two copies on your computer, then run your package manager command below. **Your login, playlists, watch history, and settings are stored separately and stay 100% safe.**

#### Arch Linux / CachyOS / EndeavourOS / Manjaro (AUR) *(Still in progress)*
*AUR publishing is ready and waiting on `aur.archlinux.org` to re-open new account registrations. In the meantime, Arch users can install via **Cargo (`cargo binstall phaenna`)**, **Homebrew**, or **Option 1** above:*
```bash
# Coming soon once AUR registrations reopen:
yay -S phaenna-bin
# (or: paru -S phaenna-bin)
```

#### macOS & Linux (Homebrew)
*For Mac or Linux users who manage apps with Homebrew (automatically installs `mpv`, `yt-dlp`, `deno`, and `ffmpeg` too):*
```bash
# Install once:
brew install abdullah-binmadhi/phaenna/phaenna

# Update anytime with:
brew upgrade phaenna
```

#### Debian / Ubuntu / Linux Mint / Pop!_OS (APT)
*For Debian & Ubuntu users who want Phaenna updated by `sudo apt upgrade`:*
```bash
# Add Phaenna's repository once:
curl -fsSL https://abdullah-binmadhi.github.io/Phaenna/apt/phaenna.gpg | sudo tee /usr/share/keyrings/phaenna.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/phaenna.gpg] https://abdullah-binmadhi.github.io/Phaenna/apt stable main" | sudo tee /etc/apt/sources.list.d/phaenna.list >/dev/null

# Install once:
sudo apt update && sudo apt install phaenna

# Updates automatically whenever you run:
sudo apt update && sudo apt upgrade
```
*(Standalone `.deb` and Fedora/openSUSE `.rpm` installers are also attached to every versioned GitHub Release.)*

#### Windows (Scoop)
*For Windows users who manage terminal apps with Scoop:*
```powershell
# Install once:
scoop bucket add phaenna https://github.com/abdullah-binmadhi/Phaenna
scoop install phaenna

# Update anytime with:
scoop update phaenna
```

#### Rust / Cargo (`crates.io` & `cargo-binstall`)
*For Rust users who prefer installing tools through Cargo:*
```bash
# Fast install (downloads ready-made app in ~2 seconds):
cargo binstall phaenna

# Or build from source:
cargo install phaenna
```

---

### How Updates Work

- **Installed with Option 1 (All-In-One Installer):** You don't have to do anything! Whenever a new version comes out, Phaenna automatically downloads it, verifies it, and **restarts itself into the new version** inside your same terminal window. If you are watching a video, listening to Music, or downloading, Phaenna waits politely until you finish before restarting.
  - Press **`[U]`** anytime inside Phaenna to check update status and read what's new.
  - Open **Settings (`s`) → Auto-Update Mode** to switch between **Auto-Install** *(default)*, **Notify Me**, or **Disabled**.
  - You can also run **`phaenna update`** from any terminal to check or install updates manually.
- **Installed with Option 2 (Package Manager):** Just update your computer normally (`yay`, `brew upgrade`, `sudo apt upgrade`, `scoop update`, or `cargo install`). Phaenna automatically detects your package manager and shows the matching update command inside the app instead of trying to overwrite system files.
- **Not sure which install method you're using?** Run **`phaenna doctor`** in your terminal to see your active install method and check that all media tools are ready.

---

### Raspberry Pi / Linux ARM64
Dedicated low-RAM setup scripts are available in [docs/raspberry-pi.md](docs/raspberry-pi.md).

### Apple Silicon (Asahi Linux)
Optional hardware video decoding (Apple AVD 4K SDR & 10-bit HDR) setup notes are available in [docs/asahi-linux.md](docs/asahi-linux.md).

---

### Getting Started
Open your installed terminal (**Ghostty**, **Kitty**, **WezTerm**, **Rio**, or **Windows Terminal**) and run:

```bash
phaenna
```

Press **`?`** anytime inside Phaenna to view the interactive shortcut guide.
