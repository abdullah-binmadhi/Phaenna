```text
          .   |   .            ____  _   _    _    _____ _   _ _   _    _
       \   \  |  /   /        |  _ \| | | |  / \  | ____| \ | | \ | |  / \
     ---  .-/---\-.  ---      | |_) | |_| | / _ \ |  _| |  \| |  \| | / _ \
          | | * | |           |  __/|  _  |/ ___ \| |___| |\  | |\  |/ ___ \
     ---  '-\---/-'  ---      |_|   |_| |_/_/   \_\_____|_| \_|_| \_/_/   \_\
       /   /  |  \   \
          '   |   '         Fast, Ad-Free YouTube & Music App  |  v2.5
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
- **Handy Extras Built In:** Safe Google Sign-In, Watch History & Continue Watching sync, Offline Downloads, 7-Day Upload Calendar, Personal Watch Stats, Mobile Phone Remote (QR code), Smart TV Casting, and 1-click self-updates.

---

## Installation & Updates

### macOS & Linux

#### First-Time Install — Pick a Terminal *(Important)*
> **Why this matters:** Standard built-in terminals make video thumbnails and album covers look blurry or pixelated. Installing **Ghostty** or **Kitty** gives you razor-sharp artwork, smooth scrolling, and clean transparent backgrounds.

Each command below installs your chosen terminal along with Phaenna and its media player tools (`mpv`, `yt-dlp`, `deno`, `ffmpeg`) automatically.

**Option A — Install with Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal ghostty
```

**Option B — Install with Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --terminal kitty
```

#### Update Phaenna *(Already Have a Terminal)*
Updates Phaenna and its media tools without reinstalling a terminal:
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.sh | bash -s -- --no-terminal
```

---

### Windows 10 / 11 (PowerShell)

#### First-Time Install — Pick a Terminal *(Important)*
> **Why this matters:** The classic Windows Command Prompt cannot display sharp video thumbnails or album covers. Pick any of these three modern Windows terminals for crisp artwork and smooth performance:
> - **WezTerm** — Fast, GPU-powered, sharp thumbnails and rich customization.
> - **Rio** — Ultra-fast modern terminal with crisp artwork (the closest Windows sibling to Ghostty/Kitty).
> - **Windows Terminal** — Microsoft's modern terminal with built-in image support and zero setup friction.

**Option A — Install with WezTerm:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wezterm
```

**Option B — Install with Rio:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal rio
```

**Option C — Install with Windows Terminal:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -Terminal wt
```

#### Update Phaenna *(Already Have a Terminal)*
Updates Phaenna and its media tools without touching your terminal:
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Phaenna/main/install.ps1))) -NoTerminal
```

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
