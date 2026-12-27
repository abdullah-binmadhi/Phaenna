<div align="center">

```text
  ✦   ██████╗ ██╗  ██╗ █████╗ ███████╗███╗   ██╗███╗   ██╗ █████╗   ✦
      ██╔══██╗██║  ██║██╔══██╗██╔════╝████╗  ██║████╗  ██║██╔══██╗
      ██████╔╝███████║███████║█████╗  ██╔██╗ ██║██╔██╗ ██║███████║
      ██╔═══╝ ██╔══██║██╔══██║██╔══╝  ██║╚██╗██║██║╚██╗██║██╔══██║
      ██║     ██║  ██║██║  ██║███████╗██║ ╚████║██║ ╚████║██║  ██║
      ╚═╝     ╚═╝  ╚═╝╚═╝  ╚═╝╚══════╝╚═╝  ╚═══╝╚═╝  ╚═══╝╚═╝  ╚═╝
 ═══ ◈ ═══  4K YOUTUBE THEATRE · MUSIC STUDIO · KARAOKE STAGE  ═══ ◈ ═══
```

### Watch sharper ad-free YouTube, stream YouTube Music with a 10-band EQ, and sing word-by-word Karaoke — in one fast, lightweight terminal app.

![Version](https://img.shields.io/badge/version-v2.9.1-6366f1?style=flat-square)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-0ea5e9?style=flat-square)
![Tests](https://img.shields.io/badge/tests-223%20passing-10b981?style=flat-square)
![Sign-In](https://img.shields.io/badge/sign--in-Zero%20Chromium-f59e0b?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-64748b?style=flat-square)

Works with **mouse & keyboard** · Runs on **macOS, Windows & Linux** · **Updates itself** automatically

[Demo](#demo) · [The 4 Stages](#the-4-stages-at-a-glance) · [Install](#install-in-seconds) · [Cinema Modes](#pick-a-performance-profile-p) · [Zero-Chromium Sign-In](#3--zero-chromium-google-sign-in-600-mb-lighter) · [Shortcuts](#handy-keyboard-shortcuts)

</div>

---

## Demo

https://github.com/user-attachments/assets/5bd339eb-e127-4a01-97a5-e6269d898e5f

---

## The 4 Stages at a Glance

Jump effortlessly between YouTube feeds, Music, Karaoke, and live 4K playback controls with single keys or mouse clicks:

```text
  ╭──────────────────────────────────╮   ╭──────────────────────────────────╮
  │  [1–6]  VIDEO THEATRE            │   │  [7]  YOUTUBE MUSIC              │
  │                                  │   │                                  │
  │        ▶  4K · 120Hz · PiP       │   │        ▂ ▅ █ ▆ ▄ ▇ ▃ ▅  ♪        │
  │                                  │   │                                  │
  │  Crisp thumbnails & Shorts grid  │   │  Home, albums, artists & queues  │
  │  SponsorBlock & ad auto-skip     │   │  10-band EQ + 18 sound presets   │
  │  19 bespoke anime loading art    │   │  Synced lyrics & Up Next drawer  │
  ╰──────────────────────────────────╯   ╰──────────────────────────────────╯

  ╭──────────────────────────────────╮   ╭──────────────────────────────────╮
  │  [K]  KARAOKE STAGE              │   │  [p]  PLAYBACK STUDIO            │
  │                                  │   │                                  │
  │      ▓▓▓▓▓▓▓▓▓░░░░░  1x·2x·3x    │   │      ◈ SHADER · AUDIO · SUBS     │
  │                                  │   │                                  │
  │  Live word-by-word lyric sweep   │   │  5 thermal & 4K scaling profiles │
  │  Vocal reduction & instrumental  │   │  Original voice (1-key toggle)   │
  │  Fullscreen stage + Arabic RTL   │   │  Live transparent video comments │
  ╰──────────────────────────────────╯   ╰──────────────────────────────────╯
```

```mermaid
flowchart TD
    classDef start fill:#4f46e5,stroke:#312e81,color:#ffffff,stroke-width:2px
    classDef hub fill:#0f172a,stroke:#6366f1,color:#ffffff,stroke-width:2px
    classDef s1 fill:#0284c7,stroke:#075985,color:#ffffff
    classDef s2 fill:#7c3aed,stroke:#5b21b6,color:#ffffff
    classDef s3 fill:#059669,stroke:#065f46,color:#ffffff
    classDef s4 fill:#d97706,stroke:#92400e,color:#ffffff
    classDef leaf fill:#f1f5f9,stroke:#94a3b8,color:#0f172a

    START(["Run 'phaenna' in your terminal"]):::start --> HUB(["Navigate with 1–7, Mouse, or /"]):::hub

    HUB --> S1["1–6 · Video Theatre"]:::s1
    HUB --> S2["7 · YouTube Music"]:::s2
    HUB --> S3["K · Karaoke Stage"]:::s3
    HUB --> S4["p · Playback Studio"]:::s4

    S1 --> S1A["Continue Watching · Home · Shorts · Subs"]:::leaf
    S1 --> S1B["19 Bespoke Anime Loading Screens"]:::leaf
    S1 --> S1C["Right-Click Actions · Offline Vault (D)"]:::leaf

    S2 --> S2A["10-Band Equalizer & 18 Presets (e)"]:::leaf
    S2 --> S2B["Albums, Artists & Playlist Sync"]:::leaf

    S3 --> S3A["Word-by-Word Sweep (z · w/W)"]:::leaf
    S3 --> S3B["Vocal Reduction & Fullscreen (v · F)"]:::leaf

    S4 --> S4A["4K Shaders · 120Hz Motion · PiP"]:::leaf
    S4 --> S4B["Original Voice (d) · Live Comments"]:::leaf
```

---

## Phaenna vs. YouTube in a Web Browser

Browser tabs load a full rendering engine, ad trackers, and heavy JavaScript just to play a single video. Phaenna streams directly into `mpv` with a lean native Rust interface and zero bundled Chromium bloat:

```text
  Typical Memory While Browsing
  Web Browser (YouTube)   ██████████████████████████  800 MB – 2.5 GB+
  Phaenna (Native Rust)   █████░░░░░░░░░░░░░░░░░░░░░  ~150 – 400 MB

  App Download / Engine Footprint
  Browser / Electron App  ██████████████████████████  500 MB – 1 GB+
  Phaenna (Zero-Chromium) █░░░░░░░░░░░░░░░░░░░░░░░░░  ~20 MB single binary
```

| Feature | YouTube in a Browser | Phaenna |
| :--- | :--- | :--- |
| **Memory (RAM) Usage** | Heavy (~800 MB – 2.5 GB+ per session) | Featherweight (~150 – 400 MB while browsing) |
| **App Footprint** | Full browser engine (500 MB – 1 GB+) | Tiny single binary (~20 MB, **no 600 MB Chromium**) |
| **Browsing Speed** | Sluggish page reloads & heavy scripts | Instant startup & snappy GPU-rendered grids |
| **Video Quality** | Often washed out or soft in browsers | Sharper 4K playback + optional 120Hz motion via `mpv` |
| **Audio Quality** | Standard browser audio | Studio-grade audio + 10-band Equalizer (18 presets) |
| **Ads & Sponsors** | Pre-roll ads, mid-roll ads & sponsors | Built-in ad & SponsorBlock auto-skipping |
| **Auto-Dubbed Videos** | Forces awkward AI dubs on foreign videos | Original creator voice by default (1-key `d` toggle) |
| **Music & Karaoke** | Separate heavy tabs, no Karaoke mode | Built-in YouTube Music + word-by-word Karaoke stage |
| **Loading Experience** | Blank spinning wheel | 19 bespoke dark-manga & anime loading screens |
| **Battery & Heat** | Drains laptop battery quickly | 5 thermal/performance modes that keep fans quiet |
| **Comments While Watching** | Scroll away from the video | Transparent live comment overlay right over video |
| **Extras Built In** | Requires multiple extensions | Watch Stats (`A`), 7-Day Calendar (`c`), Phone QR Remote (`m`), TV Cast (`C`) |

---

## Install in Seconds

Pick **one** of the two paths below — both give you the exact same Phaenna experience:

| Path | Who Is It For? | How Updates Work |
| :--- | :--- | :--- |
| **[Option 1: All-In-One Installer](#option-1--all-in-one-installer-recommended-for-most-people)** | **Most people & first-time users.** Installs a crisp GPU terminal, media tools (`mpv`, `yt-dlp`, `deno`, `ffmpeg`), and Phaenna in one step — **no 600 MB Chromium download**. | **Automatic inside Phaenna.** Downloads verified releases and restarts cleanly when idle. |
| **[Option 2: Package Manager](#option-2--package-managers-for-system-updaters)** | **Users who already have a modern terminal** and manage apps via `brew`, `apt`, `scoop`, `cargo`, or `yay`. | **Automatic with your system updater.** Phaenna detects your manager and never fights it. |

---

### Option 1 — All-In-One Installer *(Recommended for Most People)*

> **Why terminal choice matters:** Classic built-in terminals blur or pixelate thumbnails and album covers. **Ghostty**, **Kitty**, or **KDE Konsole** (macOS/Linux) and **WezTerm**, **Rio**, or **Windows Terminal** (Windows) deliver razor-sharp artwork and silky scrolling.

#### macOS & Linux *(x86_64 & ARM64 — Zero-Chromium)*

Installs your chosen terminal, required media tools (`mpv`, `yt-dlp`, `deno`, `ffmpeg`), and the SHA256-verified Phaenna binary:

**With Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal ghostty
```

**With Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal kitty
```

**Already have a modern terminal (Ghostty, Kitty, Konsole, WezTerm)?**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --no-terminal
```

*(Append `--from-source` to compile locally via Cargo instead of downloading the prebuilt binary. On Linux distros where Ghostty is not in the default repo, the installer will prompt you to install Ghostty directly or use `--terminal kitty`.)*

#### Windows 10 / 11 *(PowerShell)*

> **Pick your terminal:** **WezTerm** (GPU-powered, rich customization), **Rio** (ultra-fast sibling to Ghostty/Kitty), or **Windows Terminal** (zero-friction Microsoft default).

**With WezTerm:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wezterm
```

**With Rio:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal rio
```

**With Windows Terminal:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wt
```

**Already have a modern terminal?**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -NoTerminal
```

---

### Option 2 — Package Managers *(For System Updaters)*

> **Switching from Option 1 to a package manager?** Remove the standalone binary first (`rm ~/.local/bin/phaenna` on macOS/Linux) so you only keep one copy. Your login vault, playlists, watch history, and settings are stored separately and remain 100% intact.

#### macOS & Linux (Homebrew)
*Automatically installs `mpv`, `yt-dlp`, `deno`, and `ffmpeg` alongside Phaenna:*
```bash
# Install once:
brew install abdullah-binmadhi/phaenna/phaenna

# Update anytime:
brew upgrade phaenna
```

#### Debian / Ubuntu / Linux Mint / Pop!_OS (Signed APT)
*Updates automatically whenever you run `sudo apt upgrade` (`amd64` & `arm64`):*
```bash
# Add Phaenna's signed repository once:
curl -fsSL https://abdullah-binmadhi.github.io/Phaenna/apt/phaenna.gpg | sudo tee /usr/share/keyrings/phaenna.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/phaenna.gpg] https://abdullah-binmadhi.github.io/Phaenna/apt stable main" | sudo tee /etc/apt/sources.list.d/phaenna.list >/dev/null

# Install once:
sudo apt update && sudo apt install phaenna

# Update anytime:
sudo apt update && sudo apt upgrade
```
*(Run `phaenna doctor` afterward if you need `deno` or the latest standalone `yt-dlp`. Direct `.deb` and Fedora/openSUSE `.rpm` packages are also attached to every versioned GitHub Release.)*

#### Windows (Scoop)
```powershell
# Install once:
scoop bucket add phaenna https://github.com/abdullah-binmadhi/Phaenna
scoop install phaenna

# If you don't already have the media stack on PATH:
scoop bucket add extras
scoop install extras/mpv main/yt-dlp main/deno main/ffmpeg

# Update anytime:
scoop update phaenna
```

#### Rust / Cargo (`crates.io` & `cargo-binstall`)
```bash
# Fast prebuilt binary (~2 seconds):
cargo binstall phaenna

# Or compile from crates.io:
cargo install phaenna --locked
```
*(Cargo installs the `phaenna` binary only — ensure `mpv`, `yt-dlp`, `deno`, and `ffmpeg` are on your `PATH`, and verify with `phaenna doctor`.)*

#### Arch Linux / CachyOS / EndeavourOS / Manjaro (AUR) *(Coming Soon)*
*AUR publishing (`phaenna-bin`) is wired up and waiting on `aur.archlinux.org` to reopen new account registrations. Meanwhile, Arch users can install with **Option 1 (`install.sh`)**, **`cargo binstall phaenna`**, or **Homebrew**:*
```bash
# Once AUR registrations reopen:
yay -S phaenna-bin
# (or: paru -S phaenna-bin)
```

---

### Everyday CLI Commands

```text
  phaenna                        Launch Phaenna TUI
  phaenna doctor                 Verify mpv, yt-dlp, deno, ffmpeg, Sign-In engine & cleanup status
  phaenna update                 Check for and install the latest verified release
  phaenna update --check         Check whether a newer version is available without installing
  phaenna logs                   Inspect recent Phaenna debug logs (--mpv for latest mpv log)
  phaenna report --open          Export a privacy-scrubbed bug report & open GitHub Issues
  phaenna remote                 Start standalone LAN Mobile Companion QR Remote (default :8485)
  phaenna --import-cookies PATH  Import Netscape cookies.txt into isolated auth.json vault (0600)
  phaenna --clear-cache          Clear cached feeds & thumbnails on startup
  phaenna --version              Show installed version
```

### Dedicated Hardware Guides

- **Raspberry Pi / uConsole (Linux ARM64):** Low-RAM native build scripts & optional USB offline vault setup in [docs/raspberry-pi.md](docs/raspberry-pi.md).
- **Apple Silicon (Asahi Linux):** Zero-copy 4K SDR & 10-bit HDR Apple Video Decoder (`apple_avd`) VA-API setup in [docs/asahi-linux.md](docs/asahi-linux.md).

---

## Inside Each Stage

### 1 · Cinema Playback, 19 Bespoke Loading Screens & Playback Studio (`p`)

Every video opens cleanly in a dedicated `mpv` cinema window while Phaenna streams SponsorBlock skip timestamps, original creator audio tracks, chapters, and live transparent comments:

```text
  ┌─────────────────────┐      ┌──────────────────────────┐      ┌──────────────────────────┐
  │   YOUTUBE STREAM    │      │   PHAENNA PIPELINE       │      │   DEDICATED MPV CINEMA   │
  │  4K · HDR · Multi-  │ ───► │  yt-dlp + deno solver    │ ───► │  19 Bespoke Loading Art  │
  │  Audio · Chapters   │      │  SponsorBlock Auto-Skip  │      │  4K Shaders · 120Hz PiP  │
  └─────────────────────┘      └──────────────────────────┘      └──────────────────────────┘
```

- **19 Bespoke Anime Loading Screens (`v2.9.1`):** Replaced legacy splash screens with 19 curated dark-manga, ink, impasto, *Death Note*, and *Serial Experiments Lain* plates — each with its own full-screen layout, custom frame silhouette, typography, animated atmosphere, and tailored progress bar. Shuffles through all 19 without repeats, with crisp Arabic, CJK, and multi-byte UTF-8 wrapping.
- **Original Audio First:** Never get trapped in robotic auto-dubs — Phaenna picks the creator's original voice automatically and lets you switch tracks anytime with **`d`**.
- **Live Comments Over Video:** Read multi-page comments, expand nested threads, translate comments (`t` / `T`), and post replies right over playback.
- **Right-Click Everything:** Right-click any video, song, album, or sidebar playlist for instant actions (*Play Now*, *Play Next*, *Add to Karaoke*, *Subscribe*, *Not Interested*, *Create / Rename / Delete Playlists*).

#### Pick a Performance Profile (`p`)

Tune video clarity against RAM, fan noise, and battery life live inside **Playback Studio**:

```text
  Swift      Speed ██████████  RAM ██░░░░░░░░  Heat ██░░░░░░░░   Instant start · 1440p HW VP9 · 0 shaders
  Efficient  Speed ████████░░  RAM ███░░░░░░░  Heat ███░░░░░░░   ~350 MB RAM · 48M buf · Light Luma CAS
  Balanced   Speed ███████░░░  RAM █████░░░░░  Heat █████░░░░░   ~650 MB RAM · Cool HW VP9 · 1x 4:4:4 + Deblock
  Quality    Speed █████░░░░░  RAM ██████████  Heat ████████░░   ~1.4 GB RAM · 512M buf · Full 4K 2x Master
  Manual     Speed ▒▒▒▒▒▒▒▒▒▒  RAM ▒▒▒▒▒▒▒▒▒▒  Heat ▒▒▒▒▒▒▒▒▒▒   Full custom GPU, shader, codec & 120Hz control
```

| Profile | Best paired with |
| :--- | :--- |
| **Swift** *(Default)* | Instant playback, laptops on battery, and zero GPU shader overhead |
| **Efficient** | Lightweight sharpening (`Light Luma CAS`) while keeping fans silent |
| **Balanced** | Daily desktop viewing with crisp chroma reconstruction & deblocking |
| **Quality** | 4K monitors and desktop GPUs when you want full 2x cinema mastering |
| **Manual** | Fine-tuning shaders, `120Hz` Cadence/Smooth motion, and codec priority yourself |

---

### 2 · YouTube Music (`7`) & Fullscreen Karaoke Stage (`K`)

Browse your Music home feed, playlists, albums, and artists inside Tab **`7`**, sculpt your sound with a **10-band Equalizer (18 curated presets)**, or send any track straight to **Karaoke Mode (`K`)**:

```mermaid
flowchart LR
    classDef m1 fill:#7c3aed,stroke:#5b21b6,color:#ffffff
    classDef m2 fill:#0284c7,stroke:#075985,color:#ffffff
    classDef m3 fill:#059669,stroke:#065f46,color:#ffffff
    classDef m4 fill:#d97706,stroke:#92400e,color:#ffffff

    M["Music Feed / Search /<br/>Saved Playlists (7)"]:::m1 --> EQ["10-Band EQ &<br/>18 Sound Presets (e)"]:::m2
    EQ --> PLAY["Gapless Audio +<br/>Synced Lyrics Drawer (d)"]:::m3
    M -- "Press K" --> KAR["Karaoke Stage<br/>Word Sweep · Vocal Reduce · 3x Text"]:::m4
```

```text
  ╭───────────────────────────────────────────────────────────────────────────────────╮
  │  KARAOKE STAGE  ·  [F] Fullscreen  [z] Size: 2x  [v] Reduced Vocals  [w/W] Sweep  │
  ├───────────────────────────────────────────────────────────────────────────────────┤
  │                                                                                   │
  │                  " Midnight lights are fading on the boulevard "                  │
  │               ▸  " SINGING OUT LOUD WHILE THE WORLD SLOWS DOWN "                  │
  │                    ███████████████████████░░░░░░░░░░░░░░░░░░░░                    │
  │                                                                                   │
  │    10-Band EQ:  32Hz ▅  64Hz ▆  125Hz ▆  250Hz ▅  500Hz ▄  1k ▅  4k ▇  16k ▆      │
  ╰───────────────────────────────────────────────────────────────────────────────────╯
```

- **Connected Arabic & RTL Lyrics:** Full HarfBuzz-shaped Arabic & bidirectional lyric rendering.
- **Per-Song Timing Memory:** Nudge beat sync (`[` / `]`) or word-coloring sweep speed (`w` / `W`) and Phaenna remembers it for that song.
- **Vocal Reduction (`v`):** Switch live between *Original*, *Reduced Vocals*, and *Instrumental*.

---

### 3 · Zero-Chromium Google Sign-In (~600 MB Lighter)

Press **`L`** anytime to sign in for your personal feed, subscriptions, playlists, likes, watch history, and Continue Watching sync — without ever downloading a separate 600 MB Chromium binary:

```mermaid
flowchart LR
    classDef a fill:#4f46e5,stroke:#312e81,color:#ffffff
    classDef b fill:#0284c7,stroke:#075985,color:#ffffff
    classDef c fill:#059669,stroke:#065f46,color:#ffffff
    classDef d fill:#0f172a,stroke:#f59e0b,color:#ffffff

    L["Press L<br/>Sign In"]:::a --> B1["Existing Browser Popup<br/>Chrome · Firefox · Brave · Zen · Edge · Flatpak"]:::b
    L --> B2["macOS Built-In<br/>Safari WebKit"]:::b
    L --> B3["Tab 3 Fallback<br/>Netscape Cookie Import"]:::b
    B1 & B2 & B3 --> V["Isolated auth.json Vault<br/>0600 Permissions"]:::d
    V --> S["Synced Home, Subs,<br/>Playlists & History"]:::c
```

- **Upgrading from an older Phaenna install?** Press **`U`** (or run `phaenna doctor`) — Phaenna detects whether Chromium was installed by your package manager (`brew`, `pacman`, `apt`/`snap`, `dnf`, `zypper`, `apk`, `nix`, or `flatpak`) and verifies another browser is ready before giving you an exact, one-key **`[c]` copyable cleanup command** to reclaim ~600 MB. Your saved logins inside Phaenna's vault stay signed in.

---

## Hands-Free Automatic Updates

When installed via Option 1, Phaenna updates itself silently in the background and never interrupts active playback. When installed via a package manager, it detects your manager and displays the right system upgrade command instead.

```mermaid
sequenceDiagram
    autonumber
    participant App as Phaenna
    participant Rel as Verified GitHub Release
    actor You

    App->>Rel: Checks on launch for newer release
    Rel-->>App: Update + SHA256SUMS ready
    App-->>You: Subtle badge & plain-English What's New (U)
    Note over App,You: Waits politely if watching video, playing Music, or downloading
    App->>Rel: Downloads binary & verifies SHA256 checksum
    App-->>App: Swaps binary cleanly & restarts in the same terminal
    App-->>You: Right back where you left off
```

- Open **Settings (`s`) → Auto-Update Mode** to choose **Auto-Install** *(default)*, **Notify Me**, or **Disabled**.
- Press **`U`** anytime to check status and read plain-English release notes.

---

## Live App Preview

```text
╭───────────────────────────────────────────────────────────────────────────────────────────────────╮
│  ◈ PHAENNA v2.9.1    [1] Continue  [2] Home  [3] Shorts  [4] Subs  [5] History  [6] Later  [7] ♪  │
├───────────────────────────────────────────────────────────────────────────────────────────────────┤
│  ┌────────────────────────────┐  ┌────────────────────────────┐  ┌────────────────────────────┐   │
│  │ ▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ │  │ ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓ │  │ ░░░░░░░░░░░░░░░░░░░░░░░░░░ │   │
│  │ ▒▒▒▒▒▒  4K THUMBNAIL  ▒▒▒▒ │  │ ▓▓▓▓▓▓  4K THUMBNAIL  ▓▓▓▓ │  │ ░░░░░░  4K THUMBNAIL  ░░░░ │   │
│  │ ▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒ [18:42] │  │ ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓ [24:10] │  │ ░░░░░░░░░░░░░░░░░░ [11:05] │   │
│  └────────────────────────────┘  └────────────────────────────┘  └────────────────────────────┘   │
│  ▸ Building a Zero-Latency Synth  How Film Grain Works in 4K HDR   Deep Dive: Spatial Audio       │
│    Studio Lab · 142K · 2d ago     Cinema Craft · 89K · 5h ago      Sound Forge · 64K · 1d ago     │
│    ████████████░░░░░░  62%        [SponsorBlock Active]            [Original Voice]               │
├───────────────────────────────────────────────────────────────────────────────────────────────────┤
│  [/] Search  [Enter] Details  [Space] Play  [p] Studio  [K] Karaoke  [A] Pulse  [U] Updates  [?]  │
╰───────────────────────────────────────────────────────────────────────────────────────────────────╯
```

---

## Handy Keyboard Shortcuts

*(Everything works with your **mouse** too — left-click tabs, cards, buttons, and scrub bars; right-click for context menus or to close modals! Press **`?`** inside Phaenna anytime for the live guide.)*

### Anywhere
| Key | What it does |
| :--- | :--- |
| `1` – `7` / `Tab` | Switch top tabs (Continue Watching · Home · Shorts · Subs · History · Watch Later · Music) |
| `/` | Open Search Studio (search with live suggestions or paste any YouTube URL) |
| `p` | Open **Playback Studio** (quality, 4K shaders, 120Hz motion, audio, captions) |
| `K` | Send selected track to **Karaoke Stage** / open Karaoke |
| `A` / `c` | Open **Phaenna Pulse** watch stats (`A`) or **7-Day Upload Calendar** (`c`) |
| `L` / `T` / `U` | Manage Google Sign-In (`L`), switch theme (`T`), or open Updates & What's New (`U`) |
| `m` / `C` | Open Mobile Phone QR Remote (`m`) or Smart TV Cast (`C`) |
| `s` / `,` | Open Settings & Command Hub |
| `?` | Open the interactive Shortcut Guide |

<details>
<summary><b>Browsing & Feeds shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `Arrows` / `h j k l` | Navigate video grids, playlists, and menus |
| `Enter` / `Space` | Open video details (`Enter`) or play immediately (`Space`) |
| `PgDn` / `PgUp` | Scroll a full page and auto-load more videos |
| `n` / `]` / `g` / `G` | Load more videos (`n`/`]`) or jump to top (`g`) / bottom (`G`) |
| `f` / `r` | Filter & sort feed (`f`) or refresh for new uploads (`r`) |
| `a` / `w` / `D` | Add to Continue Watching (`a`), toggle Watch Later (`w`), or Download offline (`D`) |
| `x` / `X` / `u` | Not interested (`x`), hide channel (`X`), or undo last hide (`u`) |
| `S` | Switch Shorts between Algorithm Suggested and Subscribed channels |

</details>

<details>
<summary><b>Video Playback & mpv shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `Space` / `k` | Play or pause playback |
| `j` / `l` | Seek back / forward 10 seconds |
| `Left` / `Right` | Step back / forward 5 seconds |
| `-` / `+` | Adjust volume in 5% steps |
| `d` | Toggle between original creator voice and AI-dubbed audio track |
| `c` | Toggle subtitles / captions |
| `f` / `Esc` | Toggle fullscreen video |
| `p` / `P` *(in mpv)* | Float Picture-in-Picture (`p`) or cycle PiP corner & size (`P`) |
| `i` / `I` *(in mpv)* | Show video info overlay for 6s (`i`) or pin it live (`I`) |

</details>

<details>
<summary><b>YouTube Music (Tab 7) & Karaoke Stage shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `Click` / `Enter` | Single-click previews; double-click or `Enter` plays or opens |
| `Space` / `<` / `>` | Play/pause, previous track, or next track |
| `e` | Open the **10-Band Audio Equalizer** (18 sound profiles) |
| `d` *(Music)* | Toggle the right-side Up Next & Synced Lyrics drawer |
| `K` | Add the selected song straight to your Karaoke queue |
| `z` *(Karaoke)* | Cycle lyric size between Normal (`1x`), Large (`2x`), and Jumbo (`3x`) |
| `w` / `W` *(Karaoke)* | Slow down (`w`) or speed up (`W`) word-by-word lyric sweep (saved per song) |
| `[` / `]` *(Karaoke)* | Nudge lyric beat timing earlier or later |
| `v` *(Karaoke)* | Cycle vocal reduction (*Original*, *Reduced Vocals*, *Instrumental*) |
| `F` / `f` *(Karaoke)* | Toggle Fullscreen Karaoke Stage (`Tab` toggles floating queue) |

</details>

<details>
<summary><b>Video Details & Live Comments shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `Tab` / `Shift+Tab` | Switch focus between Video Info, Chapters, and Comments |
| `u` / `v` | Like (`u`) or Dislike (`v`) the current video |
| `c` | Open the creator's full Channel page |
| `Enter` / `h` / `l` | Expand or collapse comment threads and step through replies |
| `m` / `r` | Write a new comment (`m`) or reply directly (`r`) |
| `t` / `T` / `g` | Translate a comment (`t`), full thread (`T`), or pick target language (`g`) |

</details>

---

## Tested on Every Platform

Phaenna runs **223 automated tests** across **macOS, Windows, and Linux** in CI before every release — covering playback orchestration, auth vaults, zero-Chromium browser & cleanup detection, loading art baking, BiDi/RTL shaping, and update verification.

```bash
cargo test
```

---

<div align="center">

```text
 ═══ ◈ ═══  Built for crisp, distraction-free watching  ·  MIT License  ·  Phaenna  ═══ ◈ ═══
```

</div>
