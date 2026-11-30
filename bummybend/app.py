"""bummybend: live databending on the GPU.

Two windows: OUTPUT (clean picture, put it fullscreen on the HDMI out) and CONTROLS (knobs).
Keys work in either window:
  F / F11  output fullscreen        Esc  leave fullscreen
  Space    freeze the input         R    random patch
  K        kill all effects         P    snapshot to ~/Pictures/bummybend
"""
import argparse
import json
import struct
import threading
import time
import zlib
from pathlib import Path

import glfw
import numpy as np
from imgui_bundle import imgui, imgui_knobs
from rendercanvas.glfw import RenderCanvas, loop
from wgpu.utils.imgui import ImguiRenderer

from .audio import AudioIn, AudioOut, audio_sources
from .codecs import CODECS, SAMPLE_BYTES
from .codecstage import CodecStage
from .effects import (EFFECTS, GROUP_COLORS, GROUPS, IDS, NEEDS_AUDIO, NEEDS_SRC2, RESOLUTIONS, SPECTRAL, defaults,
                      randomize)
from .engine import Engine, request_device
from .source import Source, best_mode, capture_devices, capture_modes, media_files

STATE = Path.home() / ".config" / "bummybend" / "state.json"
SNAPS = Path.home() / "Pictures" / "bummybend"

STRIP_W = 150
OFF = (0.15, 0.15, 0.18)
LEFT_W = 372
TAB_LABELS = {"READ": "READ", "BYTES": "BYTES", "DITHER": "DITHER", "SHOW": "SHOW", "HW": "FAULTS", "DIST": "DISTORT", "MOD": "MODULATE", "TIME": "TIME",
              "FFT": "FFT", "MIX": "MIX", "CODEC": "CODEC", "FRAME": "FRAMES"}


def load_state():
    P = defaults()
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
        self.monitor_index = args.monitor
        self._win_rect = None
        self.tex_ref, self.tex_version = None, -1
        self.target_fps = args.fps

        self.engine.configure(*self.res())
        self.load_costs()
        self.refresh_sources()
        self.target = ""
        self.open_source(args.source or self.default_source())

        # The output is paced by the input: each draw waits for the next frame from the card (see
        # draw_output), so max_fps here is only a ceiling and vsync stops tearing.
        self.out = RenderCanvas(title="bummybend OUTPUT", size=(960, 540), update_mode="continuous",
                                max_fps=1000, vsync=True)
        self._no_input = threading.Event()        # never set: waiting on it is a plain frame timer
        self.out_ctx = self.out.get_wgpu_context()
        self.out_fmt = self.out_ctx.get_preferred_format(self.device.adapter).replace("-srgb", "")
        self.out_ctx.configure(device=self.device, format=self.out_fmt)
        self.out.request_draw(self.draw_output)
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
        self.ui.request_draw(self.imgui.render)
        self.ui.add_event_handler(self.on_key_ui, "key_down")
        self.ui.add_event_handler(self.on_close, "close")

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
        if self.devices:
            return self.devices[0][1]
        for label, path in self.files:
            if "costa-rica" in label:
                return path
        return self.files[0][1] if self.files else ""

    def cap_mode(self, target):
        if not target.startswith("/dev/"):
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

    def toggle_fullscreen(self, leave=False):
        win = self.out._window
        mon = glfw.get_window_monitor(win)
        if mon:
            x, y, w, h = self._win_rect or (100, 100, 960, 540)
            glfw.set_window_monitor(win, None, x, y, w, h, 0)
        elif not leave:
            try:
                self._win_rect = (*glfw.get_window_pos(win), *glfw.get_window_size(win))
            except Exception:
                self._win_rect = None
            monitors = glfw.get_monitors()
            m = monitors[min(self.monitor_index, len(monitors) - 1)]
            mode = glfw.get_video_mode(m)
            glfw.set_window_monitor(win, m, 0, 0, mode.size.width, mode.size.height, mode.refresh_rate)

    def kill(self):
        for eid in IDS:
            self.P[eid] = 0.0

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

    def on_key_ui(self, ev):
        if not imgui.get_io().want_text_input:
            self.on_key(ev)

    def on_close(self, ev):
        save_state(self.P)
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
        ch, v = imgui_knobs.knob(label, value * 100, 0.0, 100.0, 0.5, fmt, variant=variant, size=size,
                                 flags=imgui_knobs.ImGuiKnobFlags_.drag_vertical)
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
        cost = self.costs["fx"].get(eid) if self.costs else None
        imgui.set_item_tooltip(e["hint"] + "\n\nTap: off / full.  Big knob: amount."
                               + (f"\nCosts about {cost:.1f} ms of GPU per frame here." if cost is not None else ""))
        kc = color if on else (0.45, 0.45, 0.5)
        ch, v = self.knob("AMOUNT", P[eid], "%.0f%%", 48, imgui_knobs.ImGuiKnobVariant_.wiper_dot, kc)
        if ch:
            P[eid] = v
        imgui.same_line()
        ch, v = self.knob(e["x"], P[eid + "_x"], "%.0f", 40, imgui_knobs.ImGuiKnobVariant_.tick, kc)
        if ch:
            P[eid + "_x"] = v
        if e["y"]:
            imgui.same_line()
            ch, v = self.knob(e["y"], P[eid + "_y"], "%.0f", 40, imgui_knobs.ImGuiKnobVariant_.tick, kc)
            if ch:
                P[eid + "_y"] = v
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

        items = [(t, "CAPTURE  " + l) for l, t in self.devices] + [(t, "FILE  " + l) for l, t in self.files]
        v = self.combo("SOURCE", self.target, items)
        if v is not None and v != self.target:
            P["capmode"] = ""
            self.open_source(v)
        if self.target.startswith("/dev/"):
            modes = [("", "auto (most real frames)")] + [
                (f"{f} {w}x{h}@{fps}", f"{f} {w}x{h} @ {fps}") for f, w, h, fps in capture_modes(self.target)
                if w >= 1280 or fps >= 50]
            v = self.combo("CAPTURE", P.get("capmode", ""), modes)
            if v is not None and v != P.get("capmode", ""):
                P["capmode"] = v
                self.open_source(self.target)
        v = self.combo("2ND SOURCE", P.get("src2", ""), [("", "(none)")] + items)
        if v is not None and v != P.get("src2", ""):
            P["src2"] = v
            self.open_source2()
        v = self.combo("AUDIO IN", P.get("audio_in", ""), [("", "default input")] + self.audio_list)
        if v is not None:
            P["audio_in"] = v
        if imgui.small_button("rescan devices"):
            self.refresh_sources()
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
        imgui.set_item_tooltip("On: the video is one endless stream, so effects move from frame to frame.")
        imgui.same_line()
        if self.toggle("PIXEL", P["pixel"], GROUP_COLORS["DIST"], (90, 30)):
            P["pixel"] = not P["pixel"]
        imgui.set_item_tooltip("Chunky nearest-neighbour scaling instead of smooth.")
        imgui.same_line()
        if self.toggle("FREEZE", P["freeze"], (0.3, 0.7, 1.0), (90, 30)):
            P["freeze"] = not P["freeze"]
        imgui.set_item_tooltip("Hold the input frame [space]")
        if self.toggle("RANDOM [R]", False, OFF, (115, 34)):
            randomize(P)
        imgui.same_line()
        if self.toggle("KILL ALL [K]", False, OFF, (115, 34)):
            self.kill()
        imgui.same_line()
        if self.toggle("SNAP [P]", False, OFF, (100, 34)):
            self.snapshot()
        fs = bool(glfw.get_window_monitor(self.out._window))
        if self.toggle("FULLSCREEN OUTPUT [F]", fs, (0.95, 0.95, 0.95), (230, 34)):
            self.toggle_fullscreen()
        imgui.same_line()
        ch, v = self.knob("MIX", P["mix"], "%.0f%%", 44, imgui_knobs.ImGuiKnobVariant_.wiper_dot, (0.95, 0.95, 0.95))
        if ch:
            P["mix"] = v
        if self.status:
            imgui.text_wrapped(self.status)
        imgui.end_child()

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
        imgui.end()


def main():
    ap = argparse.ArgumentParser(description="bummybend: live databending")
    ap.add_argument("--source", help="/dev/videoN or a video file (loops in real time)")
    ap.add_argument("--res", choices=RESOLUTIONS, help="bend resolution")
    ap.add_argument("--monitor", type=int, default=0, help="monitor index for fullscreen output")
    ap.add_argument("--fps", type=int, default=60, help="output frame rate")
    ap.add_argument("--ui-size", type=int, nargs=2, default=[1280, 760], metavar=("W", "H"))
    args = ap.parse_args()
    App(args)
    loop.run()
