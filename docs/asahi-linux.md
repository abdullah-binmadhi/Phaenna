# Apple Silicon (Asahi Linux) — Hardware Video Decode Guide

Phaenna runs smoothly on Apple Silicon Macs running Linux out of the box (falling back to `Smooth CPU Queue` if no hardware decoder bridge is present), and **automatically activates zero-copy 4K hardware decoding** (including 4K SDR & 10-bit HDR VP9/HEVC/H.264) as soon as the Apple Video Decoder (`apple_avd`) VA-API driver is installed.

> **Why Phaenna uses OpenGL for Asahi VA-API:** When Phaenna detects `asahi_drv_video.so` / VA-API on Apple Silicon Linux, it automatically pairs `--vo=gpu-next --hwdec=vaapi,auto-safe` with `--gpu-api=opengl`. This uses Mesa Asahi’s zero-copy EGL DMABUF interop (`GL_EXT_EGL_image_storage`) and avoids the green/magenta UV chroma-plane offset artifact currently seen with Vulkan DMABUF import on Asahi.

---

## 1. Check Kernel AVD Support

First verify your `linux-asahi` kernel exposes the Apple Video Decoder (`avd`):

```bash
grep -H . /sys/class/video4linux/*/name
```

You should see an entry ending in `:avd` (and usually `:apple-msr` for hardware format conversion).

---

## 2. Install the VA-API Bridge & `vainfo`

`mpv` and FFmpeg use **VA-API**, while the `apple_avd` kernel driver exposes **V4L2 stateless** decoding. Installing the Asahi VA-API bridge (`asahi_drv_video.so`) connects them.

### Arch Linux ARM (`asahi-alarm`)
```bash
sudo pacman -S --needed libva-utils
yay -S libva-v4l2_request-asahi
```
*(Or `paru -S libva-v4l2_request-asahi`.)*

### Fedora Asahi Remix / Other Distros
Install `libva-utils` plus your distribution’s `asahi-va-driver` / `libva-v4l2_request` package (or build from [AsahiLinux/asahi-va-driver](https://github.com/AsahiLinux/asahi-va-driver) / `sofus13/libva-v4l2_request` via Meson).

---

## 3. Verify Hardware Decode

Run `vainfo` (no environment variables are normally needed):

```bash
vainfo
```

Expected output includes `asahi-va-driver` and `VAEntrypointVLD` for:
* `VAProfileH264ConstrainedBaseline` / `Main` / `High`
* `VAProfileHEVCMain` / `VAProfileHEVCMain10`
* `VAProfileVP9Profile0` / `VAProfileVP9Profile2`

*(Note: M1/M2 silicon does not have hardware AV1 decoding even on macOS; Phaenna automatically prefers VP9 on M1/M2 and avoids software AV1 CPU burn.)*

Restart `phaenna` once after installing the driver — with **Auto Optimal** (`hwdec = "auto_zero_copy"`), Phaenna will automatically detect VA-API and switch off `Smooth CPU Queue`.

---

## 4. Troubleshooting

### `avd ...: failed to boot` in `journalctl -k` (Arch `asahi-alarm`)
If `vainfo` looks healthy but `mpv` times out or falls back to CPU decode, check kernel logs:

```bash
journalctl -k -b | grep -i avd
```

If you see `avd ...video-codec: failed to boot`, your `avd-fw` package may contain miscompiled firmware blobs (a known issue with early `asahi-alarm/avd-fw 0.2-1` builds where `.ARM.exidx` shifted the Cortex-M3 vector table off offset `0x00`). Update `avd-fw` once fixed upstream, or verify `/usr/lib/firmware/apple/avd-fw-*.bin` against the official `AsahiLinux/avd-fw` release tarball and reload `apple_avd`:

```bash
sudo modprobe -r apple_avd && sudo modprobe apple_avd
```
