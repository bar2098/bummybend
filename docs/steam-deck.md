# Changes made to this Steam Deck for bummybend

Everything bummybend changed outside its own folder, so nothing is a surprise later.
SteamOS itself (`/usr`, the read-only system image) was **not** touched: no
`steamos-readonly disable`, nothing that an update would wipe. System changes are only in
`/etc`, the writable place SteamOS keeps for local configuration, which updates normally keep.

## System changes (needed sudo)

### 1. Capture card never goes to sleep (2026-11-30)
- **File:** `/etc/udev/rules.d/90-ms2109-no-autosuspend.rules`
- **Why:** the MacroSilicon MS2109 HDMI capture card (USB ID 534d:2109) was being put into USB
  power-saving sleep 2 seconds after being plugged in. That switched off its HDMI input, so the
  Mac saw "MacroSilicon" for a moment and then lost the display.
- **What it does:** sets `power/control=on` for that card only, every time it's plugged in.
- **Undo:**
  ```
  sudo rm /etc/udev/rules.d/90-ms2109-no-autosuspend.rules
  sudo udevadm control --reload-rules
  ```

### 2. GPU held at full clock only while bummybend runs (2026-11-30)
- **Files:**
  - `/etc/bummybend/gpu-level`: root-owned helper that only accepts `high` or `auto` and writes
    it to the AMD GPU's `power_dpm_force_performance_level`.
  - `/etc/sudoers.d/bummybend`: lets the deck user run exactly
    `/etc/bummybend/gpu-level high` and `/etc/bummybend/gpu-level auto` without a password.
    Nothing else.
- **Why:** the GPU idles at 200 MHz and takes ~4 s to reach 1600 MHz, which dropped frames
  whenever heavy effects were switched on.
- **What happens:** `run.sh` switches the GPU to `high` when bummybend starts and back to `auto`
  (normal power saving) when it quits, including when it's closed or killed. Battery life is
  normal the rest of the time. If these files are missing, bummybend still starts normally,
  just without the lock.
- **Source copies:** `deck/gpu-level`, `deck/sudoers-bummybend`, `deck/README-gpu.txt`
- **Undo:**
  ```
  sudo rm /etc/sudoers.d/bummybend /etc/bummybend/gpu-level
  sudo rmdir /etc/bummybend
  ```

### Earlier one-off (no longer in effect)
Before item 2 existed, the GPU was locked by hand once with
`echo high | sudo tee /sys/class/drm/card0/device/power_dpm_force_performance_level`.
That kind of setting resets on reboot and is now handled by item 2.

## Files in your home folder (no sudo, just bummybend's own data)
- `~/Desktop/bummybend/`: the app. `.venv/` inside it is its Python environment.
- `~/.config/bummybend/state.json`: your last knob settings, restored at launch.
- `~/.config/bummybend/costs-1280x720.json`, `costs-1920x1080.json`: measured GPU cost of each
  effect on this Deck, used by the GPU LOAD meter. Recreate with
  `.venv/bin/python -m bummybend.bench 1280x720`.
- `~/Pictures/bummybend/`: snapshots taken with SNAP [P].
- `~/benchrun.sh`: a test script used while measuring dropped frames. Safe to delete.

## Capture card facts worth remembering
- The card is a MacroSilicon **MS2109** on USB 2.0. Its "1080p60" sends 30 real frames a second
  plus 30 empty ones, a limit of the chip that no driver can change. **1280x720 at 60 is real 60 fps**,
  and bummybend picks that automatically ("CAPTURE: auto").
- For real 1080p60, use a USB 3.0 card (e.g. MS2130-based) in a USB 3 port.
