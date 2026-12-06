# bummybend on a Steam Deck

The AppImage runs as it is in Desktop Mode: put it in `~/Applications`, make it executable, and start it.
With an external screen plugged in (a dock's HDMI out), the clean output goes fullscreen there and the
controls stay on the Deck's own screen.

Gaming Mode shows one window at a time and mirrors it to the external screen, so the two-window layout
only works in Desktop Mode.

Two optional system tweaks follow. Both live in `/etc`, the place SteamOS keeps for local configuration:
the read-only system image is never touched, and each has its undo.

## 1. Keep a MacroSilicon MS2109 capture card awake

The cheap USB 2 capture cards built on the MS2109 chip (USB ID `534d:2109`) are put into USB power
saving two seconds after they are plugged in. That switches their HDMI input off, and the source device
loses its display. A udev rule stops it for that card only:

    echo 'ACTION=="add", SUBSYSTEM=="usb", ATTR{idVendor}=="534d", ATTR{idProduct}=="2109", ATTR{power/control}="on"' \
      | sudo tee /etc/udev/rules.d/90-ms2109-no-autosuspend.rules
    sudo udevadm control --reload-rules

Undo: `sudo rm /etc/udev/rules.d/90-ms2109-no-autosuspend.rules && sudo udevadm control --reload-rules`

That card sends 30 real frames a second at 1080p (padded to "60" with empty ones), a limit of the chip;
bummybend picks its 1280x720 mode, which is a real 60. For real 1080p60 use a USB 3 card (for example
one built on the MS2130) on a USB 3 port.

## 2. Hold the GPU at full clock while bummybend runs

The Deck's GPU idles at 200 MHz and takes a few seconds to ramp up, which can drop frames at the moment
heavy effects are switched on. bummybend looks for a helper at `/etc/bummybend/gpu-level`; if it is
there (and may be run without a password), the app sets the GPU to `high` when it starts and back to
`auto` when it quits. Without the helper nothing changes.

    sudo mkdir -p /etc/bummybend
    sudo tee /etc/bummybend/gpu-level >/dev/null <<'EOF'
    #!/bin/sh
    # bummybend: set the AMD GPU's power level. "high" = hold full clock, "auto" = normal power saving.
    case "$1" in
      high|auto) ;;
      *) echo "usage: $0 high|auto" >&2; exit 2 ;;
    esac
    for f in /sys/class/drm/card*/device/power_dpm_force_performance_level; do
      [ -w "$f" ] && echo "$1" > "$f"
    done
    exit 0
    EOF
    sudo chmod 755 /etc/bummybend/gpu-level
    echo 'deck ALL=(root) NOPASSWD: /etc/bummybend/gpu-level high, /etc/bummybend/gpu-level auto' \
      | sudo tee /etc/sudoers.d/zz-bummybend >/dev/null
    sudo chmod 440 /etc/sudoers.d/zz-bummybend
    sudo visudo -c

The rule file's name matters: sudo reads `/etc/sudoers.d` in alphabetical order and the last matching
rule wins, so it must sort after SteamOS's own `wheel` rule (hence `zz-`). The rule allows exactly those
two commands and nothing else.

Check it: `sudo -k; sudo -n /etc/bummybend/gpu-level high && cat /sys/class/drm/card0/device/power_dpm_force_performance_level`
should print `high` without asking for a password. (`sudo -n /etc/bummybend/gpu-level auto` puts it back.)

Undo: `sudo rm -r /etc/bummybend /etc/sudoers.d/zz-bummybend`

## Where bummybend keeps its own files

- `~/.config/bummybend/app.json`: the last knob settings, restored at launch.
- `~/.config/bummybend/midi.json`: MIDI bindings. `~/.config/bummybend/scenes/`: saved scenes.
- `~/Pictures/bummybend/`: snapshots.
