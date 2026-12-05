"""bummybend: live databending on the GPU.

Two windows: OUTPUT (clean picture, put it fullscreen on the HDMI out) and CONTROLS (knobs).
Keys work in either window:
  F / F11  output fullscreen        Esc  leave fullscreen
  Space    freeze the input         R    random patch
  K        kill all effects         P    snapshot to ~/Pictures/bummybend
  I        swap input (capture card or video, live)
"""
import argparse
import json
import os
import struct
import sys
import threading
import time
import zlib
from pathlib import Path

# macOS: imgui-bundle ships its own GLFW; make pyGLFW load that same library, or two copies of GLFW's
# Objective-C classes end up in one process (and can crash).
if sys.platform == "darwin" and "PYGLFW_LIBRARY" not in os.environ:
    import importlib.util
    _ib = importlib.util.find_spec("imgui_bundle")
    if _ib and _ib.submodule_search_locations:
        _lib = Path(list(_ib.submodule_search_locations)[0]) / "libglfw.3.dylib"
        if _lib.exists():
            os.environ["PYGLFW_LIBRARY"] = str(_lib)

import glfw
import numpy as np

# On Linux, open windows through X11 (XWayland under a Wayland desktop like the Deck's): Wayland lets an
# app neither place its windows nor reliably go fullscreen on a chosen screen. BUMMY_WAYLAND=1 opts out.
if sys.platform.startswith("linux") and os.environ.get("BUMMY_WAYLAND") != "1" and os.environ.get("DISPLAY"):
    glfw.init_hint(glfw.PLATFORM, glfw.PLATFORM_X11)
from imgui_bundle import imgui, imgui_knobs
from rendercanvas.glfw import RenderCanvas, loop
from wgpu.utils.imgui import ImguiRenderer

from .audio import AudioIn, AudioOut, audio_sources
from .codecs import CODECS, SAMPLE_BYTES
from .codecstage import CodecStage
from .effects import (EFFECTS, GROUP_COLORS, GROUPS, IDS, NEEDS_AUDIO, NEEDS_SRC2, RESOLUTIONS, SPECTRAL, defaults,
                      randomize)
from .engine import Engine, request_device
from .midi import ACTIONS, Midi, control_label
from .source import Source, best_mode, capture_devices, capture_modes, media_files

STATE = Path.home() / ".config" / "bummybend" / "state.json"
SNAPS = Path.home() / "Pictures" / "bummybend"
MIDI_FILE = STATE.parent / "midi.json"
SCENES = STATE.parent / "scenes"
# Patch keys that belong to this machine / this moment, not to a look: never saved in or loaded from a scene.
# Bindings shipped with bummybend, used the first time a known controller is plugged in (no saved bindings yet).
DEFAULT_BINDINGS = {"midi mix": "akai-midi-mix.json"}
BINDINGS_DIR = Path(__file__).resolve().parent.parent / "bindings"
NOT_IN_SCENE = {"midi_in", "ui_zoom", "capmode", "out_monitor", "ui_monitor", "audio_in", "src2", "freeze", "res"}

STRIP_W = 150
OFF = (0.15, 0.15, 0.18)
LEFT_W = 372
TAB_LABELS = {"READ": "READ", "BYTES": "BYTES", "DITHER": "DITHER", "SHOW": "SHOW", "HW": "FAULTS", "DIST": "DISTORT", "MOD": "MODULATE", "TIME": "TIME",
              "FFT": "FFT", "MIX": "MIX", "CODEC": "CODEC", "FRAME": "FRAMES"}


def load_state():
    P = defaults()
    P["capmode"], P["out_monitor"], P["ui_monitor"], P["ui_zoom"], P["midi_in"] = "", -2, -1, 1.0, ""
    try:
        saved = json.loads(STATE.read_text())
        for k, v in saved.items():
            if k in P and type(v) is type(P[k]):
                P[k] = v
            elif k in P and isinstance(P[k], float) and isinstance(v, int):
                P[k] = float(v)
    except (OSError, ValueError):
        pass
    if P["res"] not in RESOLUTIONS:
        P["res"] = defaults()["res"]
    if P["enc"] not in CODECS:
        P["enc"] = "ulaw"
    P["freeze"] = False
    P.setdefault("capmode", "")
    return P


def save_state(P):
    try:
        STATE.parent.mkdir(parents=True, exist_ok=True)
        STATE.write_text(json.dumps(P, indent=1))
    except OSError:
        pass


def write_png(path, rgba):
    h, w = rgba.shape[:2]
    rgba = np.ascontiguousarray(rgba)
    raw = b"".join(b"\x00" + rgba[y].tobytes() for y in range(h))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(raw, 3)) + chunk(b"IEND", b""))


def lighter(c, k=0.25):
    return tuple(min(1.0, v + k) for v in c)


def two_lines(name, width=15):
    """Break a long effect name onto two lines for its button."""
    if len(name) <= width or " " not in name:
        return name
    words, best = name.split(" "), None
    for i in range(1, len(words)):
        a, b = " ".join(words[:i]), " ".join(words[i:])
        cost = max(len(a), len(b))
        if best is None or cost < best[0]:
            best = (cost, a + "\n" + b)
    return best[1]


class App:
    def __init__(self, args):
        self.device = request_device()
        self.engine = Engine(self.device)
        self.P = load_state()
        P = self.P
        if args.res:
            P["res"] = args.res
        self.frame = 0
        self.seen = self.seen2 = -1
        self._seen_j = self._seen_last = -1
        self.source = self.source2 = None
        self.stages = {}
        self.audio_in = self.audio_out = None
        self.status = ""
        self.out_fps = 0.0
        self.stats = {"dropped": 0, "late": 0, "frames": 0}
        self.sec = {"dropped": 0, "late": 0, "worst": 0.0}
        self.last_sec = dict(self.sec)
        self._fps_n, self._fps_t = 0, time.perf_counter()
        self._last_draw = None
        self._saved = json.dumps(P)
        self._save_t = time.perf_counter()
        if args.monitor is not None:
            P["out_monitor"] = args.monitor
        self._win_rect = None
        self.tex_ref, self.tex_version = None, -1
        self._open_input = False
        self.midi = Midi()
        try:
            if MIDI_FILE.exists():
                self.midi.load(MIDI_FILE)
            self.midi.changed = False
        except (OSError, ValueError) as e:
            print("could not read", MIDI_FILE, e)
        self._open_learn = self._open_midi = self._open_scenes = False
        self.midi.only = P.get("midi_in", "")
        self.kill()           # every effect starts at 0; faders latched until brought up from zero
        self.scene_name = ""
        self._dialog = None
        self._open_screens = False
        self.input_slot = "main"
        self.target_fps = args.fps

        self.engine.configure(*self.res())
        self.load_costs()
        self.refresh_sources()
        self.target = ""
        self.open_source(args.source or self.default_source())

        # The output is paced by the input: each draw waits for the next frame from the card (see
        # draw_output), so max_fps here is only a ceiling and vsync stops tearing.
        self.out = RenderCanvas(title="bummybend OUTPUT", size=(960, 540), update_mode="continuous",
                                max_fps=1000, vsync=os.environ.get("BUMMY_VSYNC", "1") != "0")
        self._no_input = threading.Event()        # never set: waiting on it is a plain frame timer
        self.out_ctx = self.out.get_wgpu_context()
        self.out_fmt = self.out_ctx.get_preferred_format(self.device.adapter).replace("-srgb", "")
        self.out_ctx.configure(device=self.device, format=self.out_fmt)
        self.out.request_draw(self.draw_output)
        # GLFW minimises a fullscreen window as soon as another window (CONTROLS) is clicked: don't.
        glfw.set_window_attrib(self.out._window, glfw.AUTO_ICONIFY, glfw.FALSE)
        self.out.add_event_handler(self.on_key, "key_down")
        self.out.add_event_handler(self.on_close, "close")

        self.ui = RenderCanvas(title="bummybend CONTROLS", size=tuple(args.ui_size), update_mode="continuous",
                               max_fps=30, vsync=False)
        ui_ctx = self.ui.get_wgpu_context()
        ui_fmt = ui_ctx.get_preferred_format(self.device.adapter).replace("-srgb", "")
        ui_ctx.configure(device=self.device, format=ui_fmt)
        self.imgui = ImguiRenderer(self.device, self.ui)
        self.imgui.set_gui(self.gui)
        self.style()
        self.set_zoom(P.get("ui_zoom", 1.0))
        self.ui.request_draw(self.imgui.render)
        self.ui.add_event_handler(self.on_key_ui, "key_down")
        self.ui.add_event_handler(self.on_close, "close")
        if args.scene:                        # after the source is open: a scene may restart it
            self.load_scene(args.scene)
        # With a second screen plugged in, the output goes fullscreen on it (or wherever it was last put)
        # once it has drawn its first frames (going fullscreen before that stalls it); controls stay a window.
        self.screen = {"out": None, "ui": None}
        self._auto_place = 30

    # ---- sources ------------------------------------------------------------

    def res(self):
        w, h = self.P["res"].split("x")
        return int(w), int(h)

    def frame_bytes(self):
        W, H = self.res()
        return W * H * (2 if self.P["bytes"] == "yuv" else 4)

    def refresh_sources(self):
        self.devices = capture_devices()
        self.files = media_files()
        self.audio_list = audio_sources()
        self.modes = {dev: capture_modes(dev) for _l, dev in self.devices}

    def source_label(self, target):
        if not target:
            return "(none)"
        for label, dev in self.devices:
            if dev == target:
                return label
        return Path(target).name

    def load_costs(self):
        """Per-effect GPU costs measured by `python -m bummybend.bench WxH` on this machine."""
        try:
            self.costs = json.loads((STATE.parent / f"costs-{self.P['res']}.json").read_text())
        except (OSError, ValueError):
            self.costs = None

    def gpu_estimate(self):
        """Estimated GPU ms per frame for the current patch (FFT effects share one pass)."""
        if not self.costs:
            return None
        fx = self.costs["fx"]
        on = [e for e in IDS if self.P[e] > 0 and e in fx]
        spec = [fx[e] for e in on if e in SPECTRAL]
        return self.costs["base"] + sum(fx[e] for e in on if e not in SPECTRAL) + (max(spec) if spec else 0.0)

    def default_source(self):
        # a capture card if there is one: on macOS / Windows skip built-in cameras and screen capture
        not_cards = ("camera", "capture screen", "desk view", "facetime", "obs virtual")
        cards = [t for label, t in self.devices if not any(w in label.lower() for w in not_cards)]
        if cards:
            return cards[0]
        if self.files:
            return self.files[0][1]
        return self.devices[0][1] if self.devices else ""

    def cap_mode(self, target):
        if not target.startswith("/dev/"):    # capture modes: V4L2 only
            return None
        if self.P.get("capmode"):
            try:
                f, rest = self.P["capmode"].split(" ")
                wh, fps = rest.split("@")
                w, h = wh.split("x")
                return (f, int(w), int(h), int(fps))
            except ValueError:
                pass
        return best_mode(target)

    def open_source(self, target):
        if self.source:
            self.source.stop()
        self.seen = -1
        self.target = target
        yuv = self.P["bytes"] == "yuv"
        self.source = Source(target, *self.res(), yuv=yuv, mode=self.cap_mode(target)) if target else None
        for st in self.stages.values():
            st.stop()
        self.stages = {}

    def open_source2(self):
        if self.source2:
            self.source2.stop()
        self.seen2 = -1
        t = self.P.get("src2", "")
        self.source2 = Source(t, *self.res(), yuv=self.P["bytes"] == "yuv") if t else None

    def restart_all(self):
        self.engine.configure(*self.res())
        self.open_source(self.target)
        if self.source2:
            self.open_source2()

    def set_res(self, res):
        if res != self.P["res"]:
            self.P["res"] = res
            self.load_costs()
            self.restart_all()

    # ---- compressed-video stages, audio --------------------------------------

    def update_stages(self):
        P = self.P
        want = {"jpeg": P["jpeg"] > 0, "h264": P["h264drop"] > 0 or P["h264rep"] > 0}
        pix = "yuyv422" if P["bytes"] == "yuv" else "rgba"
        for kind, on in want.items():
            st = self.stages.get(kind)
            # quality and keyframe gap are fixed when an encoder starts, so restart it when they move
            stale = st is not None and ((kind == "jpeg" and st.quality != 2 + round((1 - P["jpeg_x"]) * 29)) or
                                        (kind == "h264" and st.gap != 10 + round(P["h264drop_x"] * 290)))
            if st is not None and (not on or stale):
                st.stop()
                del self.stages[kind]
                st = None
            if on and st is None:
                W, H = self.res()
                self.stages[kind] = CodecStage(kind, W, H, pix, lambda: self.P)
                self._seen_j = self._seen_last = -1

    def update_audio(self):
        P = self.P
        need_in = any(P[n] > 0 for n in NEEDS_AUDIO)
        if need_in and (self.audio_in is None or self.audio_in.device != P["audio_in"]):
            if self.audio_in:
                self.audio_in.stop()
            self.audio_in = AudioIn(P["audio_in"])
        elif not need_in and self.audio_in:
            self.audio_in.stop()
            self.audio_in = None
        if P["soundloop"] > 0 and self.audio_out is None:
            self.audio_out = AudioOut()
        elif P["soundloop"] <= 0 and self.audio_out:
            self.audio_out.stop()
            self.audio_out = None

    def effective(self):
        """The knob values this frame, after AUDIO MOVES KNOBS."""
        P = self.P
        if P["audmod"] <= 0 or not self.audio_in:
            return P
        lvl = self.audio_in.loudness(P["audmod_x"])
        d = P["audmod"]
        Q = dict(P)
        for eid in IDS:
            if eid not in ("audmod", "trails") and Q[eid] > 0:
                Q[eid] = max(0.0, min(1.0, Q[eid] * (1 - d + d * lvl * 1.6)))
        return Q

    # ---- frame --------------------------------------------------------------

    def pull_frames(self):
        P = self.P
        nbytes = self.frame_bytes()
        if self.source and not P["freeze"]:
            seq, fr = self.source.latest(self.seen)
            if fr is not None and fr.size == nbytes:
                if self.seen >= 0 and seq - self.seen > 1:
                    self.stats["dropped"] += seq - self.seen - 1
                    self.sec["dropped"] += seq - self.seen - 1
                self.seen = seq
                j, h = self.stages.get("jpeg"), self.stages.get("h264")
                if j:
                    j.push(fr)
                elif h:
                    h.push(fr)
                else:
                    self.engine.upload(fr)
            j, h = self.stages.get("jpeg"), self.stages.get("h264")
            if j and h:                                     # JPEG output feeds the H.264 stage
                s, jf = j.latest(self._seen_j)
                if jf is not None:
                    self._seen_j = s
                    h.push(jf)
            last = h or j
            if last:
                s, lf = last.latest(self._seen_last)
                if lf is not None and lf.size == nbytes:
                    self._seen_last = s
                    self.engine.upload(lf)
        if any(P[n] > 0 for n in NEEDS_SRC2) and P.get("src2"):
            if self.source2 is None:
                self.open_source2()
            s2, f2 = self.source2.latest(self.seen2)
            if f2 is not None and f2.size == nbytes:
                self.seen2 = s2
                self.engine.upload2(f2)

    def draw_output(self):
        P = self.P
        if not self.midi.bindings and not MIDI_FILE.exists():
            self.default_bindings()
        self.midi.process(P, self.action, self.toggle_fx)
        self.midi.update_lights(P)
        if self.midi.changed:
            self.midi.changed = False
            try:
                self.midi.save(MIDI_FILE)
            except OSError as e:
                self.status = f"could not save MIDI bindings: {e}"
        if self._auto_place:
            self._auto_place -= 1
            if not self._auto_place:
                self.auto_place()
        # wait for the next input frame (or one frame period, if there is no input / it is frozen)
        live = self.source is not None and not P["freeze"] and not self.source.error
        ev = self.source.new_frame if live else self._no_input
        ev.wait(timeout=(1.25 if live else 1.0) / self.target_fps)
        if live:
            ev.clear()
        now = time.perf_counter()
        if self._last_draw is not None:
            dt = (now - self._last_draw) * 1000
            if dt > 1500 / self.target_fps:
                self.stats["late"] += 1
                self.sec["late"] += 1
            self.sec["worst"] = max(self.sec["worst"], dt)
        self._last_draw = now

        self.update_stages()
        self.update_audio()
        self.pull_frames()
        if self.audio_in and (P["audmix"] > 0 or P["soundloop"] > 0):
            self.engine.set_audio(self.audio_in.samples())
        if self.audio_out and self.engine.loop_active:
            self.audio_out.write(self.engine.read_grab())

        enc = self.device.create_command_encoder()
        Q = self.effective()
        self.engine.run(enc, Q, self.frame)
        w, h = self.out.get_physical_size()
        self.engine.composite(enc, w, h, Q)
        self.engine.blit(enc, self.out_ctx.get_current_texture().create_view(), self.out_fmt)
        self.device.queue.submit([enc.finish()])
        self.frame += 1
        self.stats["frames"] += 1
        self._fps_n += 1
        if now - self._fps_t >= 1.0:
            self.out_fps = self._fps_n / (now - self._fps_t)
            self._fps_n, self._fps_t = 0, now
            self.last_sec = dict(self.sec)
            self.sec = {"dropped": 0, "late": 0, "worst": 0.0}
            self._log_n = getattr(self, "_log_n", 0) + 1
            if self._log_n % 5 == 0:                    # a line every 5 s, for watching from a terminal
                ls = self.last_sec
                on = [e for e in IDS if P[e] > 0]
                print(f"[stats] out {self.out_fps:.1f} fps  in {self.source.fps if self.source else 0:.1f} fps  "
                      f"last sec: {ls['dropped']} skipped {ls['late']} late worst {ls['worst']:.1f} ms  "
                      f"total {self.stats['dropped']} skipped / {self.stats['late']} late of {self.stats['frames']}  "
                      f"res {P['res']}  on: {','.join(on) or '-'}", flush=True)
        if now - self._save_t > 3:
            self._save_t = now
            s = json.dumps(P)
            if s != self._saved:
                save_state(P)
                self._saved = s

    # ---- actions ------------------------------------------------------------

    def monitors(self):
        """[(monitor, 'name  WxH @ Hz')] for every connected screen."""
        out = []
        for m in glfw.get_monitors():
            mode = glfw.get_video_mode(m)
            name = glfw.get_monitor_name(m)
            name = name.decode() if isinstance(name, bytes) else name
            out.append((m, f"{name}  {mode.size.width}x{mode.size.height} @ {mode.refresh_rate} Hz"))
        return out

    def builtin_monitor(self):
        """Index of the Steam Deck's own screen (the eDP panel), else the physically smallest screen."""
        monitors = glfw.get_monitors()
        for i, m in enumerate(monitors):
            name = glfw.get_monitor_name(m)
            name = (name.decode() if isinstance(name, bytes) else name or "").upper()
            if name.startswith(("EDP", "LVDS", "DSI")):
                return i
        if not monitors:
            return 0
        return min(range(len(monitors)), key=lambda i: glfw.get_monitor_physical_size(monitors[i])[0] or 1e9)

    # Wayland (the Deck's desktop) won't let an app move its windows, but it will put a window
    # fullscreen on a chosen screen. So each window is either fullscreen on a screen, or a plain window.
    def place(self, which, index):
        """Put OUTPUT or CONTROLS fullscreen on screen `index`, or back to a window if index is None.
        The other window gets out of the way if it was fullscreen on that same screen."""
        monitors = glfw.get_monitors()
        if index is not None and not monitors:
            return
        if index is not None:
            index = min(index, len(monitors) - 1)
        canvas = self.out if which == "out" else self.ui
        win = canvas._window
        other = "ui" if which == "out" else "out"
        if index is not None and self.screen.get(other) == index:
            self.place(other, None)
        if index is None:
            if glfw.get_window_monitor(win):
                w, h = (960, 540) if which == "out" else (1280, 760)
                glfw.set_window_monitor(win, None, 100, 100, w, h, 0)
        else:
            m = monitors[index]
            mode = glfw.get_video_mode(m)
            glfw.set_window_monitor(win, m, 0, 0, mode.size.width, mode.size.height, mode.refresh_rate)
            self.P["out_monitor" if which == "out" else "ui_monitor"] = index
        self.screen[which] = index

    def auto_place(self):
        try:
            n = len(glfw.get_monitors())
            if n > 1:
                want = int(self.P.get("out_monitor", -2))
                if not 0 <= want < n:
                    want = next(i for i in range(n) if i != self.builtin_monitor())
                self.place("out", want)
                ui = int(self.P.get("ui_monitor", -1))
                if 0 <= ui < n and ui != want:
                    self.place("ui", ui)
        except Exception as e:
            print("could not place windows:", e)

    def toggle_fullscreen(self, leave=False):
        if self.screen["out"] is not None:
            self.place("out", None)
        elif not leave:
            n = len(glfw.get_monitors())
            want = int(self.P.get("out_monitor", -2))
            if not 0 <= want < n:
                deck = self.builtin_monitor()
                want = next((i for i in range(n) if i != deck), 0)
            self.place("out", want)

    def screen_menu(self):
        """SCREENS: choose which screen the output and the controls go fullscreen on."""
        if self._open_screens:
            self._open_screens = False
            imgui.open_popup("SCREENS")
        if not imgui.begin_popup("SCREENS"):
            return
        mons = self.monitors()
        deck = self.builtin_monitor()
        for which, title in (("out", "OUTPUT FULLSCREEN ON:"), ("ui", "CONTROLS FULLSCREEN ON:")):
            imgui.text_colored(imgui.ImVec4(0.6, 1, 0.9, 1), title)
            for i, (_m, label) in enumerate(mons):
                tag = "   (Steam Deck screen)" if i == deck and len(mons) > 1 else ""
                if imgui.selectable(f"  {i + 1}.  {label}{tag}##{which}{i}", self.screen[which] == i, 0,
                                    imgui.ImVec2(560, 30))[0]:
                    self.place(which, i)
            if imgui.selectable(f"  in a window##{which}win", self.screen[which] is None, 0,
                                imgui.ImVec2(560, 30))[0]:
                self.place(which, None)
                if which == "ui":
                    self.P["ui_monitor"] = -1
            imgui.dummy(imgui.ImVec2(1, 6))
        imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1), "Remembered for next time. [F] toggles the output, [Esc] leaves.")
        imgui.end_popup()

    def set_zoom(self, z):
        """Zoom the whole CONTROLS window, like a browser's zoom: bigger for small screens."""
        z = round(min(2.5, max(0.5, z)), 2)
        try:
            z = self.ui.set_zoom(z) or z
        except Exception as e:
            self.status = f"zoom not available: {e}"
            return
        self.P["ui_zoom"] = round(z, 2)

    def default_bindings(self):
        """First run with a known controller: load the bindings bummybend ships for it."""
        for name in self.midi.names():
            for key, file in DEFAULT_BINDINGS.items():
                if key in name.lower() and (BINDINGS_DIR / file).exists():
                    try:
                        self.midi.load(BINDINGS_DIR / file)
                        self.status = f"loaded the default bindings for {name.split(':')[0]}"
                        self.kill()               # latch the new faders too
                    except (OSError, ValueError) as e:
                        self.status = f"could not load {file}: {e}"
                    return

    def toggle_fx(self, eid):
        self.P[eid] = 0.0 if self.P[eid] > 0 else 1.0

    def action(self, name):
        if name == "random":
            randomize(self.P)
        elif name == "kill":
            self.kill()
        elif name == "snap":
            self.snapshot()
        elif name == "fullscreen":
            self.toggle_fullscreen()
        elif name in ("scene_next", "scene_prev"):
            names = self.scene_list()
            if names:
                i = names.index(self.scene_name) if self.scene_name in names else -1
                i = (i + (1 if name == "scene_next" else -1)) % len(names)
                self.load_scene(names[i])

    # ---- scenes: the knob patch + the MIDI bindings --------------------------------

    def scene_list(self):
        return sorted(p.stem for p in SCENES.glob("*.json")) if SCENES.is_dir() else []

    def save_scene(self, name=None):
        if not name:
            have = set(self.scene_list())
            name = next(f"scene-{n:02d}" for n in range(1, 1000) if f"scene-{n:02d}" not in have)
        SCENES.mkdir(parents=True, exist_ok=True)
        patch = {k: v for k, v in self.P.items() if k not in NOT_IN_SCENE}
        data = {"bummybend": "scene", "version": 1, "patch": patch, "midi": self.midi.to_json()["bindings"]}
        (SCENES / f"{name}.json").write_text(json.dumps(data, indent=1))
        self.scene_name = name
        self.status = f"saved scene {name}"

    def load_scene(self, name):
        try:
            data = json.loads((SCENES / f"{name}.json").read_text())
        except (OSError, ValueError) as e:
            self.status = f"could not load {name}: {e}"
            return
        P, old_bytes, old_res = self.P, self.P["bytes"], self.P["res"]
        for k, v in data.get("patch", {}).items():
            if k in P and k not in NOT_IN_SCENE and (type(v) is type(P[k]) or
                                                     (isinstance(P[k], float) and isinstance(v, int))):
                P[k] = float(v) if isinstance(P[k], float) else v
        if "midi" in data:
            self.midi.from_json(data["midi"])
        if P["bytes"] != old_bytes or P["res"] != old_res:
            self.restart_all()
        self.scene_name = name
        self.status = f"scene {name}"

    def learnable(self, target):
        """Call right after a control: right-click it to bind a MIDI control; a dot marks a bound one."""
        if imgui.is_item_clicked(imgui.MouseButton_.right):
            self.midi.learn(target)
            self._open_learn = True
        ctl = self.midi.control_for(target)
        if ctl:
            col = (1, 0.7, 0.3, 1) if ctl in self.midi.latched else (1, 0.3, 0.7, 1)
            r = imgui.get_item_rect_max()
            imgui.get_window_draw_list().add_circle_filled(imgui.ImVec2(r.x - 5, imgui.get_item_rect_min().y + 5),
                                                           3.5, imgui.color_convert_float4_to_u32(
                                                               imgui.ImVec4(*col)))

    def target_label(self, target):
        kind, name = target.split(":", 1)
        if kind == "A":
            return ACTIONS.get(name, name)
        base = name[:-2] if name.endswith(("_x", "_y")) else name
        fx = next((e for e in EFFECTS if e["id"] == base), None)
        if fx:
            what = fx["x"] if name.endswith("_x") else fx["y"] if name.endswith("_y") else (
                "ON / OFF" if kind == "T" else "AMOUNT")
            return f"{fx['name']}: {what}"
        return name.upper()

    def kill(self):
        for eid in IDS:
            self.P[eid] = 0.0
        # Faders/knobs on effect amounts stay latched until brought back to zero.
        self.midi.latch({f"{k}:{eid}" for eid in IDS for k in ("P", "T")})

    def snapshot(self):
        SNAPS.mkdir(parents=True, exist_ok=True)
        path = SNAPS / time.strftime("bummybend-%Y%m%d-%H%M%S.png")
        write_png(path, self.engine.read_screen())
        self.status = f"saved {path}"

    def on_key(self, ev):
        k = ev.get("key", "")
        if k in ("f", "F", "F11"):
            self.toggle_fullscreen()
        elif k == "Escape":
            self.toggle_fullscreen(leave=True)
        elif k == " ":
            self.P["freeze"] = not self.P["freeze"]
        elif k in ("r", "R"):
            randomize(self.P)
        elif k in ("k", "K"):
            self.kill()
        elif k in ("p", "P"):
            self.snapshot()
        elif k in ("i", "I"):
            self._open_input = True

    def on_key_ui(self, ev):
        if not imgui.get_io().want_text_input:
            self.on_key(ev)

    def on_close(self, ev):
        save_state(self.P)
        self.midi.stop()
        for s in (self.source, self.source2, self.audio_in, self.audio_out, *self.stages.values()):
            if s:
                s.stop()
        for c in (self.out, self.ui):
            if not c.get_closed():
                c.close()

    # ---- GUI ----------------------------------------------------------------

    def style(self):
        st = imgui.get_style()
        if hasattr(st, "font_scale_main"):
            st.font_scale_main = 1.05
        st.frame_rounding = 5
        st.item_spacing = imgui.ImVec2(6, 5)
        try:
            imgui.get_io().set_ini_filename("")
        except Exception:
            pass
        st.set_color_(imgui.Col_.window_bg, imgui.ImVec4(0.06, 0.06, 0.07, 1))
        st.set_color_(imgui.Col_.child_bg, imgui.ImVec4(0.06, 0.06, 0.07, 1))
        st.set_color_(imgui.Col_.frame_bg, imgui.ImVec4(0.14, 0.14, 0.17, 1))
        st.set_color_(imgui.Col_.frame_bg_hovered, imgui.ImVec4(0.2, 0.2, 0.24, 1))
        st.set_color_(imgui.Col_.tab, imgui.ImVec4(0.12, 0.12, 0.15, 1))
        st.set_color_(imgui.Col_.tab_hovered, imgui.ImVec4(0.3, 0.3, 0.36, 1))
        st.set_color_(imgui.Col_.tab_selected, imgui.ImVec4(0.26, 0.26, 0.32, 1))

    def toggle(self, label, on, color, size):
        col = color if on else OFF
        imgui.push_style_color(imgui.Col_.button, imgui.ImVec4(*col, 1))
        imgui.push_style_color(imgui.Col_.button_hovered, imgui.ImVec4(*lighter(col, 0.12), 1))
        imgui.push_style_color(imgui.Col_.button_active, imgui.ImVec4(*lighter(col, 0.3), 1))
        imgui.push_style_color(imgui.Col_.text, imgui.ImVec4(0, 0, 0, 1) if on else imgui.ImVec4(0.8, 0.8, 0.85, 1))
        clicked = imgui.button(label, imgui.ImVec2(*size))
        imgui.pop_style_color(4)
        return clicked

    def knob(self, label, value, fmt, size, variant, color):
        def cs(c, k=0.0):
            return imgui_knobs.color_set(imgui.ImColor(*lighter(c, k), 1.0),
                                         imgui.ImColor(*lighter(c, k + 0.12), 1.0),
                                         imgui.ImColor(*lighter(c, k + 0.25), 1.0))
        imgui_knobs.set_knob_colors(imgui_knobs.KnobColors(
            primary=cs(color), secondary=cs((0.24, 0.24, 0.28)), track=cs((0.12, 0.12, 0.14))))
        imgui.begin_group()                # the whole knob (title, dial, value) is one item for right-click learn
        ch, v = imgui_knobs.knob(label, value * 100, 0.0, 100.0, 0.5, fmt, variant=variant, size=size,
                                 flags=imgui_knobs.ImGuiKnobFlags_.drag_vertical)
        imgui.end_group()
        return ch, round(v / 100, 3)

    def strip(self, e):
        P = self.P
        eid = e["id"]
        color = GROUP_COLORS[e["group"]]
        w = STRIP_W + (50 if e["y"] else 0)
        imgui.push_id(eid)
        imgui.begin_group()
        dl = imgui.get_window_draw_list()
        p = imgui.get_cursor_screen_pos()
        dl.add_rect_filled(p, imgui.ImVec2(p.x + w, p.y + 3),
                           imgui.color_convert_float4_to_u32(imgui.ImVec4(*color, 1)))
        imgui.dummy(imgui.ImVec2(w, 4))
        on = P[eid] > 0
        if self.toggle(two_lines(e["name"]), on, color, (w, 40)):
            P[eid] = 0.0 if on else 1.0
        self.learnable(f"T:{eid}")
        cost = self.costs["fx"].get(eid) if self.costs else None
        imgui.set_item_tooltip(e["hint"] + "\n\nTap: off / full.  Big knob: amount.  Right-click anything: MIDI learn."
                               + (f"\nCosts about {cost:.1f} ms of GPU per frame here." if cost is not None else ""))
        kc = color if on else (0.45, 0.45, 0.5)
        ch, v = self.knob("AMOUNT", P[eid], "%.0f%%", 48, imgui_knobs.ImGuiKnobVariant_.wiper_dot, kc)
        if ch:
            P[eid] = v
        self.learnable(f"P:{eid}")
        imgui.same_line()
        ch, v = self.knob(e["x"], P[eid + "_x"], "%.0f", 40, imgui_knobs.ImGuiKnobVariant_.tick, kc)
        if ch:
            P[eid + "_x"] = v
        self.learnable(f"P:{eid}_x")
        if e["y"]:
            imgui.same_line()
            ch, v = self.knob(e["y"], P[eid + "_y"], "%.0f", 40, imgui_knobs.ImGuiKnobVariant_.tick, kc)
            if ch:
                P[eid + "_y"] = v
            self.learnable(f"P:{eid}_y")
        imgui.end_group()
        imgui.pop_id()

    def strips(self, effects):
        avail = imgui.get_content_region_avail().x
        x = 0.0
        for k, e in enumerate(effects):
            w = STRIP_W + (50 if e["y"] else 0) + 12
            if k and x + w <= avail:
                imgui.same_line(0, 12)
            elif k:
                x = 0.0
                imgui.dummy(imgui.ImVec2(1, 6))
            x += w
            self.strip(e)

    def combo(self, label, current, items, width=250):
        """items: [(value, text)]; returns the chosen value or None."""
        chosen = None
        imgui.text(label)
        imgui.same_line(100)
        imgui.set_next_item_width(width)
        cur_text = next((t for v, t in items if v == current), str(current) if current else "(none)")
        if imgui.begin_combo("##" + label, cur_text):
            for v, t in items:
                clicked, _ = imgui.selectable(t, v == current)
                if clicked:
                    chosen = v
            imgui.end_combo()
        return chosen

    def left_column(self):
        P = self.P
        imgui.begin_child("left", imgui.ImVec2(LEFT_W, 0))
        if self.engine.cur is not None and self.tex_version != self.engine.cur_version:
            if self.tex_ref is not None:
                self.imgui.backend.unregister_texture(self.tex_ref)
            self.tex_ref = self.imgui.backend.register_texture(self.engine.cur_view)
            self.tex_version = self.engine.cur_version
        if self.tex_ref is not None:
            ow, oh = self.engine.out_size
            pw = LEFT_W - 12
            imgui.image(self.tex_ref, imgui.ImVec2(pw, pw * oh / max(1, ow)))
        imgui.text_colored(imgui.ImVec4(1, 0.3, 0.7, 1), "B U M M Y B E N D")
        imgui.same_line(LEFT_W - 150)
        if imgui.button(" - ##zoom_out"):
            self.set_zoom(P["ui_zoom"] - 0.1)
        imgui.set_item_tooltip("Zoom the controls out")
        imgui.same_line()
        imgui.text(f"UI {P['ui_zoom'] * 100:.0f}%")
        imgui.same_line()
        if imgui.button(" + ##zoom_in"):
            self.set_zoom(P["ui_zoom"] + 0.1)
        imgui.set_item_tooltip("Zoom the controls in (for small screens)")
        src_fps = self.source.fps if self.source else 0
        ls = self.last_sec
        imgui.text(f"out {self.out_fps:3.0f} fps   in {src_fps:3.0f} fps   {self.source.describe() if self.source else ''}")
        bad = ls["dropped"] or ls["late"]
        col = imgui.ImVec4(1, 0.4, 0.3, 1) if bad else imgui.ImVec4(0.5, 1, 0.5, 1)
        imgui.text_colored(col, f"last second: {ls['dropped']} input frames skipped, {ls['late']} late, "
                                f"slowest {ls['worst']:.0f} ms")
        est = self.gpu_estimate()
        budget = 1000.0 / self.target_fps
        if est is not None:
            frac = est / budget
            colr = (0.4, 0.9, 0.4) if frac < 0.75 else (1.0, 0.8, 0.2) if frac < 1.0 else (1.0, 0.3, 0.25)
            imgui.push_style_color(imgui.Col_.plot_histogram, imgui.ImVec4(*colr, 1))
            imgui.progress_bar(min(1.0, frac), imgui.ImVec2(LEFT_W - 12, 14),
                               f"GPU LOAD ~{est:.1f} of {budget:.1f} ms ({frac * 100:.0f}%)")
            imgui.pop_style_color()
            imgui.set_item_tooltip("Estimated from this machine's measured cost per effect at this bend res.\n"
                                   "Over 100% means frames will be dropped: turn something down or lower BEND RES.")
        else:
            imgui.text_colored(imgui.ImVec4(0.7, 0.7, 0.7, 1), f"GPU load: run  python -m bummybend.bench {P['res']}")
        imgui.text(f"total: {self.stats['dropped']} skipped, {self.stats['late']} late of {self.stats['frames']}")
        imgui.same_line()
        if imgui.small_button("reset"):
            self.stats = {"dropped": 0, "late": 0, "frames": 0}
        for s in (self.source, *self.stages.values()):
            if s and s.error:
                imgui.text_colored(imgui.ImVec4(1, 0.4, 0.3, 1), s.error[:56])
        imgui.separator()

        imgui.text("INPUT")
        imgui.same_line(100)
        imgui.text_colored(imgui.ImVec4(0.6, 1, 0.9, 1), self.source_label(self.target)[:30])
        imgui.text("2ND")
        imgui.same_line(100)
        imgui.text_colored(imgui.ImVec4(0.8, 0.8, 0.85, 1), self.source_label(P.get("src2", ""))[:30])
        if self.toggle("SWAP INPUT [I]", False, (0.25, 0.75, 0.65), (LEFT_W - 12, 34)):
            self._open_input = True
        imgui.set_item_tooltip("Pick a capture card or a video, live. The output keeps running.")
        v = self.combo("AUDIO IN", P.get("audio_in", ""), [("", "default input")] + self.audio_list)
        if v is not None:
            P["audio_in"] = v
        imgui.separator()

        v = self.combo("BEND RES", P["res"], [(r, r) for r in RESOLUTIONS])
        if v:
            self.set_res(v)
        v = self.combo("READ AS", P["enc"], list(CODECS.items()))
        if v:
            P["enc"] = v
        same_width = [(k, n) for k, n in CODECS.items() if SAMPLE_BYTES[k] == SAMPLE_BYTES[P["enc"]]]
        v = self.combo("WRITE AS", P["enc_out"], [("same", "same as read")] + same_width)
        if v:
            P["enc_out"] = v

        imgui.text("CHANNELS")
        imgui.same_line(100)
        tips = {1: "1 channel: the whole stream is one signal (colours bleed)",
                2: "2 channels: alternate samples are left / right",
                3: "3 channels: every third sample, so R, G and B are bent separately"}
        for c in (1, 2, 3):
            if self.toggle(str(c), int(P["channels"]) == c, (0.9, 0.9, 0.95), (36, 26)):
                P["channels"] = c
            imgui.set_item_tooltip(tips[c])
            imgui.same_line()
        imgui.new_line()
        imgui.text("BEND BYTES")
        imgui.same_line(100)
        for key, label in (("rgb", "RGB"), ("yuv", "YUV 4:2:2")):
            if self.toggle(label, P["bytes"] == key, (0.9, 0.9, 0.95), (90, 26)) and P["bytes"] != key:
                P["bytes"] = key
                self.restart_all()
            imgui.set_item_tooltip("RGB: the R,G,B bytes of every pixel.\n"
                                   "YUV 4:2:2: the Y,U,Y,V bytes a capture card sends.")
            imgui.same_line()
        imgui.new_line()
        if self.toggle("DRIFT", P["drift"], GROUP_COLORS["MOD"], (90, 30)):
            P["drift"] = not P["drift"]
        self.learnable("B:drift")
        imgui.set_item_tooltip("On: the video is one endless stream, so effects move from frame to frame.")
        imgui.same_line()
        if self.toggle("PIXEL", P["pixel"], GROUP_COLORS["DIST"], (90, 30)):
            P["pixel"] = not P["pixel"]
        self.learnable("B:pixel")
        imgui.set_item_tooltip("Chunky nearest-neighbour scaling instead of smooth.")
        imgui.same_line()
        if self.toggle("FREEZE", P["freeze"], (0.3, 0.7, 1.0), (90, 30)):
            P["freeze"] = not P["freeze"]
        self.learnable("B:freeze")
        imgui.set_item_tooltip("Hold the input frame [space]")
        if self.toggle("RANDOM [R]", False, OFF, (115, 34)):
            randomize(P)
        self.learnable("A:random")
        imgui.same_line()
        if self.toggle("KILL ALL [K]", False, OFF, (115, 34)):
            self.kill()
        self.learnable("A:kill")
        imgui.same_line()
        if self.toggle("SNAP [P]", False, OFF, (100, 34)):
            self.snapshot()
        self.learnable("A:snap")
        fs = self.screen["out"] is not None
        if self.toggle("SCREENS [F]", fs, (0.95, 0.95, 0.95), (230, 34)):
            self._open_screens = True
        self.learnable("A:fullscreen")
        imgui.set_item_tooltip("Pick which screen the output and the controls go fullscreen on.\n[F] toggles the output on the last screen picked.")
        imgui.same_line()
        ch, v = self.knob("MIX", P["mix"], "%.0f%%", 44, imgui_knobs.ImGuiKnobVariant_.wiper_dot, (0.95, 0.95, 0.95))
        if ch:
            P["mix"] = v
        self.learnable("P:mix")
        # MIDI + scenes
        names = self.midi.names()
        items = [("", "all controllers" if names else "none connected")] + [(n, n.split(":")[0]) for n in names]
        want = P.get("midi_in", "")
        if want and want not in names:
            items.append((want, want.split(":")[0] + " (unplugged)"))
        v = self.combo("MIDI IN", want, items)
        if v is not None and v != want:
            P["midi_in"] = self.midi.only = v
        if self.midi.error:
            imgui.text_colored(imgui.ImVec4(1, 0.4, 0.3, 1), self.midi.error[:52])
        if self.midi.latched:
            imgui.text_colored(imgui.ImVec4(1, 0.7, 0.3, 1),
                               f"{len(self.midi.latched)} faders latched: bring to zero to pick up")
        if self.toggle("MIDI", False, OFF, (115, 34)):
            self._open_midi = True
        imgui.set_item_tooltip("Bindings list, export / import.\nRight-click any button or knob to bind a MIDI control.")
        imgui.same_line()
        if self.toggle(f"SCENES", False, OFF, (115, 34)):
            self._open_scenes = True
        imgui.same_line()
        imgui.text_colored(imgui.ImVec4(0.8, 0.8, 0.85, 1), self.scene_name[:14])
        if self.status:
            imgui.text_wrapped(self.status)
        imgui.end_child()

    def input_menu(self):
        """SWAP INPUT: pick a capture card or a video for the main input or the 2nd source, live."""
        P = self.P
        if self._open_input:
            self._open_input = False
            self.refresh_sources()             # catches cards plugged in since last time
            imgui.open_popup("SWAP INPUT")
        io = imgui.get_io()
        imgui.set_next_window_size(imgui.ImVec2(min(820, io.display_size.x - 40), min(640, io.display_size.y - 40)))
        imgui.set_next_window_pos(imgui.ImVec2(io.display_size.x / 2, io.display_size.y / 2), imgui.Cond_.always,
                                  imgui.ImVec2(0.5, 0.5))
        if not imgui.begin_popup_modal("SWAP INPUT", None, imgui.WindowFlags_.no_resize)[0]:
            return
        slot2 = self.input_slot == "src2"
        current = P.get("src2", "") if slot2 else self.target
        imgui.text("LOAD INTO")
        imgui.same_line(110)
        for key, label in (("main", "MAIN INPUT"), ("src2", "2ND SOURCE")):
            if self.toggle(label, self.input_slot == key, (0.25, 0.75, 0.65), (140, 30)):
                self.input_slot = key
            imgui.same_line()
        imgui.new_line()
        imgui.separator()
        pick = None
        row = imgui.ImVec2(0, 30)

        imgui.text_colored(imgui.ImVec4(0.6, 1, 0.9, 1), "CAPTURE CARDS  (live)")
        if not self.devices:
            imgui.text_colored(imgui.ImVec4(0.7, 0.7, 0.7, 1), "  none found: plug one in and press RESCAN")
        for label, dev in self.devices:
            if imgui.selectable(f"  {label}##{dev}", dev == current, 0, row)[0]:
                pick = dev
            if dev == current and not slot2:
                modes = [("", "auto (most real frames)")] + [
                    (f"{f} {w}x{h}@{fps}", f"{f} {w}x{h} @ {fps}") for f, w, h, fps in self.modes.get(dev, [])
                    if w >= 1280 or fps >= 50]
                imgui.indent(24)
                v = self.combo("CAPTURE", P.get("capmode", ""), modes, 330)
                imgui.unindent(24)
                if v is not None and v != P.get("capmode", ""):
                    P["capmode"] = v
                    self.open_source(dev)
        imgui.dummy(imgui.ImVec2(1, 6))
        imgui.text_colored(imgui.ImVec4(0.6, 1, 0.9, 1), "VIDEOS  (loop in real time)")
        imgui.same_line()
        imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1), "from the media folder and " + ("~/Movies" if sys.platform == "darwin" else "~/Videos, ~/Downloads"))
        imgui.begin_child("files", imgui.ImVec2(0, -46))
        if slot2 and imgui.selectable("  (none)", not current, 0, row)[0]:
            pick = ""
        for label, path in self.files:
            if imgui.selectable(f"  {label}##{path}", path == current, 0, row)[0]:
                pick = path
        if not self.files:
            imgui.text_colored(imgui.ImVec4(0.7, 0.7, 0.7, 1), "  no videos found")
        imgui.end_child()
        imgui.separator()
        if self.toggle("OPEN VIDEO FILE...", False, (0.25, 0.75, 0.65), (200, 34)):
            self.file_dialog("video", "Open a video", Path.home())
            imgui.close_current_popup()
        imgui.same_line()
        if self.toggle("RESCAN", False, OFF, (120, 34)):
            self.refresh_sources()
        imgui.same_line()
        if self.toggle("CLOSE", False, OFF, (120, 34)):
            imgui.close_current_popup()

        if pick is not None:
            if slot2:
                if pick != P.get("src2", ""):
                    P["src2"] = pick
                    self.open_source2()
            elif pick != self.target:
                P["capmode"] = ""
                self.open_source(pick)
            imgui.close_current_popup()
        imgui.end_popup()

    def learn_popup(self):
        if self._open_learn:
            self._open_learn = False
            imgui.open_popup("MIDI LEARN")
        if not imgui.begin_popup("MIDI LEARN"):
            if self.midi.learning:            # clicked away: stop waiting
                self.midi.learning = None
            return
        m = self.midi
        target = m.learning or (m.learned[0] if m.learned else None)
        if target:
            imgui.text_colored(imgui.ImVec4(1, 0.3, 0.7, 1), self.target_label(target))
        if m.learning:
            imgui.text("Move a knob / fader or press a button on your controller...")
            cur = m.control_for(m.learning)
            imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1), f"now: {control_label(cur) if cur else 'not bound'}")
            if cur and self.toggle("UNBIND", False, OFF, (110, 30)):
                m.unbind(m.learning)
                m.learning = None
                imgui.close_current_popup()
            if cur:
                imgui.same_line()
            if self.toggle("CANCEL", False, OFF, (110, 30)):
                m.learning = None
                imgui.close_current_popup()
        else:
            imgui.text(f"bound to {control_label(m.learned[1])}" if m.learned else "")
            if self.toggle("OK", False, OFF, (110, 30)):
                imgui.close_current_popup()
        imgui.end_popup()

    def file_dialog(self, kind, title, default):
        """Native file dialog (Windows, macOS, Linux) that doesn't block the output: polled each frame."""
        try:
            from imgui_bundle import portable_file_dialogs as pfd
            filters = (["Videos", "*.mp4 *.mkv *.mov *.webm *.avi *.m4v", "All files", "*"] if kind == "video"
                       else ["bummybend files", "*.json", "All files", "*"])
            d = pfd.save_file(title, str(default), filters) if kind.startswith("export") else \
                pfd.open_file(title, str(default), filters)
            self._dialog = (kind, d)
        except Exception as e:
            self.status = f"file dialog failed: {e}"

    def poll_dialog(self):
        if not self._dialog:
            return
        kind, d = self._dialog
        try:
            if not d.ready(0):
                return
            res = d.result()
        except Exception as e:
            self._dialog, self.status = None, f"file dialog failed: {e}"
            return
        self._dialog = None
        path = res[0] if isinstance(res, list) and res else res if isinstance(res, str) else ""
        if not path:
            return
        path = Path(path)
        try:
            if kind == "export":
                if path.suffix != ".json":
                    path = path.with_suffix(".json")
                self.midi.save(path)
                self.status = f"exported bindings to {path}"
            elif kind == "import":
                self.midi.load(path)
                self.status = f"imported bindings from {path.name}"
            elif kind == "video":
                if self.input_slot == "src2":
                    self.P["src2"] = str(path)
                    self.open_source2()
                else:
                    self.P["capmode"] = ""
                    self.open_source(str(path))
        except (OSError, ValueError) as e:
            self.status = f"{kind} failed: {e}"

    def midi_menu(self):
        if self._open_midi:
            self._open_midi = False
            imgui.open_popup("MIDI")
        io = imgui.get_io()
        imgui.set_next_window_size(imgui.ImVec2(min(700, io.display_size.x - 40), min(600, io.display_size.y - 40)))
        imgui.set_next_window_pos(imgui.ImVec2(io.display_size.x / 2, io.display_size.y / 2), imgui.Cond_.always,
                                  imgui.ImVec2(0.5, 0.5))
        if not imgui.begin_popup_modal("MIDI", None, imgui.WindowFlags_.no_resize)[0]:
            return
        m = self.midi
        names = m.names()
        imgui.text_colored(imgui.ImVec4(1, 0.3, 0.7, 1), "CONTROLLERS: " + (", ".join(names) if names else "none"))
        if m.error:
            imgui.text_colored(imgui.ImVec4(1, 0.4, 0.3, 1), m.error)
        imgui.text(f"last message: {m.last or '-'}")
        imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1),
                           "Right-click any button or knob in bummybend, then move a control to bind it.")
        imgui.separator()
        imgui.begin_child("binds", imgui.ImVec2(0, -46))
        if not m.bindings:
            imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1), "no bindings yet")
        for control, target in sorted(m.bindings.items(), key=lambda kv: self.target_label(kv[1])):
            imgui.text(f"{control_label(control):14s}")
            imgui.same_line(140)
            imgui.text(self.target_label(target))
            imgui.same_line(imgui.get_content_region_avail().x + imgui.get_cursor_pos().x - 70)
            if imgui.small_button(f"unbind##{control}"):
                m.unbind(target)
        imgui.end_child()
        imgui.separator()
        if self.toggle("EXPORT", False, OFF, (110, 34)):
            self.file_dialog("export", "Export MIDI bindings", Path.home() / "bummybend-midi.json")
        imgui.same_line()
        if self.toggle("IMPORT", False, OFF, (110, 34)):
            self.file_dialog("import", "Import MIDI bindings", Path.home())
        imgui.same_line()
        if self.toggle("CLEAR ALL", False, OFF, (110, 34)):
            m.clear()
        imgui.same_line()
        if self.toggle("CLOSE", False, OFF, (110, 34)):
            imgui.close_current_popup()
        imgui.end_popup()

    def scenes_menu(self):
        if self._open_scenes:
            self._open_scenes = False
            imgui.open_popup("SCENES")
        io = imgui.get_io()
        imgui.set_next_window_size(imgui.ImVec2(min(560, io.display_size.x - 40), min(560, io.display_size.y - 40)))
        imgui.set_next_window_pos(imgui.ImVec2(io.display_size.x / 2, io.display_size.y / 2), imgui.Cond_.always,
                                  imgui.ImVec2(0.5, 0.5))
        if not imgui.begin_popup_modal("SCENES", None, imgui.WindowFlags_.no_resize)[0]:
            return
        imgui.text_colored(imgui.ImVec4(0.6, 0.6, 0.6, 1),
                           "A scene is every knob plus the MIDI bindings. Saved in ~/.config/bummybend/scenes")
        if self.toggle("< PREV", False, OFF, (100, 34)):
            self.action("scene_prev")
        self.learnable("A:scene_prev")
        imgui.same_line()
        if self.toggle("NEXT >", False, OFF, (100, 34)):
            self.action("scene_next")
        self.learnable("A:scene_next")
        imgui.same_line()
        if self.toggle("SAVE NEW", False, (1, 0.3, 0.7), (110, 34)):
            self.save_scene()
        imgui.separator()
        imgui.begin_child("scenes", imgui.ImVec2(0, -46))
        for name in self.scene_list():
            if imgui.selectable(f"  {name}##s{name}", name == self.scene_name, 0, imgui.ImVec2(340, 30))[0]:
                self.load_scene(name)
            imgui.same_line(360)
            if imgui.small_button(f"overwrite##o{name}"):
                self.save_scene(name)
            imgui.same_line()
            if imgui.small_button(f"delete##d{name}"):
                (SCENES / f"{name}.json").unlink(missing_ok=True)
                if self.scene_name == name:
                    self.scene_name = ""
        imgui.end_child()
        imgui.separator()
        if self.toggle("CLOSE", False, OFF, (110, 34)):
            imgui.close_current_popup()
        self.learn_popup()                    # right-click learn on PREV / NEXT opens on top of this window
        imgui.end_popup()

    def gui(self):
        P = self.P
        io = imgui.get_io()
        imgui.set_next_window_pos(imgui.ImVec2(0, 0))
        imgui.set_next_window_size(io.display_size)
        flags = (imgui.WindowFlags_.no_title_bar | imgui.WindowFlags_.no_resize | imgui.WindowFlags_.no_move
                 | imgui.WindowFlags_.no_collapse | imgui.WindowFlags_.no_bring_to_front_on_focus)
        imgui.begin("bummybend", None, flags)
        self.left_column()
        imgui.same_line(0, 14)
        imgui.begin_child("right", imgui.ImVec2(0, 0))
        active = [e for e in EFFECTS if P[e["id"]] > 0]
        if imgui.begin_tab_bar("groups"):
            if imgui.begin_tab_item(f"ON ({len(active)})###on")[0]:
                imgui.text_wrapped("Everything that is switched on, from every group.")
                imgui.dummy(imgui.ImVec2(1, 4))
                self.strips(active)
                imgui.end_tab_item()
            for key, title, where in GROUPS:
                group = [e for e in EFFECTS if e["group"] == key]
                n = sum(1 for e in group if P[e["id"]] > 0)
                imgui.push_style_color(imgui.Col_.text, imgui.ImVec4(*GROUP_COLORS[key], 1))
                opened = imgui.begin_tab_item(f"{TAB_LABELS.get(key, key)}{f' ({n})' if n else ''}###{key}")[0]
                imgui.pop_style_color()
                if opened:
                    imgui.text_colored(imgui.ImVec4(*GROUP_COLORS[key], 1), title)
                    imgui.text_wrapped(where)
                    if key == "MIX" and not P.get("src2"):
                        imgui.text_colored(imgui.ImVec4(1, 0.7, 0.3, 1),
                                           "Pick a 2ND SOURCE on the left for the 2ND SOURCE effects.")
                    imgui.dummy(imgui.ImVec2(1, 4))
                    self.strips(group)
                    imgui.end_tab_item()
            imgui.end_tab_bar()
        imgui.end_child()
        self.input_menu()
        self.screen_menu()
        if not imgui.is_popup_open("SCENES"):
            self.learn_popup()
        self.midi_menu()
        self.scenes_menu()
        self.poll_dialog()
        imgui.end()


def main():
    ap = argparse.ArgumentParser(description="bummybend: live databending")
    ap.add_argument("--source", help="/dev/videoN, avfoundation:NAME, dshow:NAME, or a video file (loops)")
    ap.add_argument("--res", choices=RESOLUTIONS, help="bend resolution")
    ap.add_argument("--monitor", type=int, default=None, help="monitor index for fullscreen output")
    ap.add_argument("--scene", help="start with this scene (a name from the SCENES menu)")
    ap.add_argument("--fps", type=int, default=60, help="output frame rate")
    ap.add_argument("--ui-size", type=int, nargs=2, default=[1280, 760], metavar=("W", "H"))
    args = ap.parse_args()
    App(args)
    loop.run()
