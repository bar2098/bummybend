"""MIDI controllers: right-click learn, bindings files, button lights. Works on Windows, macOS and Linux
(mido + python-rtmidi).

A binding maps one control to one target:
    control  "cc:CH:NUM"    a knob / fader / CC button          (CH is 1-16)
             "note:CH:NUM"  a pad / button sending notes
    target   "P:key"        a knob value P[key] in 0..1          (fader/knob sets it, a button flips 0 <-> 1)
             "T:eid"        an effect's on/off toggle (off <-> full, like tapping its strip)
             "B:key"        an on/off switch P[key] (drift, pixel, freeze)
             "A:name"       a one-shot action (random, kill, snap, scene_next, scene_prev)

Messages arrive on rtmidi's thread and are queued; the app applies them once per output frame on its own
thread, so the patch is never touched from two threads.
"""
import json
import queue
import threading
import time

try:
    import mido
except ImportError:                      # MIDI is optional: bummybend runs without it
    mido = None

ZERO = 3 / 127                           # "back at zero" for latched faders (a quick move can skip 0)
ACTIONS = {"random": "RANDOM", "kill": "KILL ALL", "snap": "SNAP", "scene_next": "NEXT SCENE",
           "scene_prev": "PREVIOUS SCENE", "fullscreen": "OUTPUT FULLSCREEN"}


def control_label(key):
    kind, ch, num = key.split(":")
    return f"{'CC' if kind == 'cc' else 'note'} {num}" + (f" ch {ch}" if ch != "1" else "")


class Midi:
    def __init__(self, watch=True):
        self.bindings = {}               # control -> target
        self.learning = None             # target waiting for a control to be moved
        self.learned = None              # (target, control) just learned, for the UI to show
        self.last = ""                   # last message, shown in the UI to help labelling
        self.error = "" if mido else "MIDI needs: pip install mido python-rtmidi"
        self.ports = {}                  # input name -> port
        self.outs = {}                   # input name -> matching output port (for lights)
        self.q = queue.SimpleQueue()
        self.leds = {}                   # control -> last state sent
        self.changed = False             # bindings changed since last save
        self.values = {}                 # last value seen per fader/knob
        self.latched = set()             # faders/knobs ignored until they come back to zero (after KILL ALL)
        self.only = ""                   # listen to this controller only ("" = every connected controller)
        self._stop = False
        if mido and watch:                 # watch=False: no devices (tests)
            threading.Thread(target=self._watch, daemon=True).start()

    # ---- devices ------------------------------------------------------------

    def names(self):
        return sorted(self.ports)

    def _watch(self):
        """Open every MIDI input (and its output, for lights); notice plugs and unplugs."""
        while not self._stop:
            try:
                ins = [n for n in mido.get_input_names() if "through" not in n.lower() and not n.startswith("RtMidi")]
                outs = mido.get_output_names()
            except Exception as e:
                self.error = f"MIDI: {e}"
                time.sleep(2)
                continue
            for name in list(self.ports):
                if name not in ins:
                    for d in (self.ports, self.outs):
                        p = d.pop(name, None)
                        if p:
                            try:
                                p.close()
                            except Exception:
                                pass
                    self.leds.clear()
            for name in ins:
                if name in self.ports:
                    continue
                try:
                    self.ports[name] = mido.open_input(name, callback=lambda m, n=name: self.q.put((n, m, time.monotonic())))
                    match = [o for o in outs if o == name] or [o for o in outs if o.split(":")[0] == name.split(":")[0]]
                    if match:
                        self.outs[name] = mido.open_output(match[0])
                    self.leds.clear()             # resend lights to the new device
                    self.error = ""
                except Exception as e:
                    self.error = f"MIDI {name}: {e}"
            time.sleep(1.5)

    def stop(self):
        self._stop = True
        for d in (self.ports, self.outs):
            for p in d.values():
                try:
                    p.close()
                except Exception:
                    pass

    # ---- bindings -----------------------------------------------------------

    def learn(self, target):
        self.learning = target
        self.learned = None
        self.learn_t = time.monotonic()  # only a control moved after this counts

    def control_for(self, target):
        return next((c for c, t in self.bindings.items() if t == target), None)

    def bind(self, control, target):
        for c in [c for c, t in self.bindings.items() if t == target]:
            del self.bindings[c]          # one control per target, one target per control
        self.bindings[control] = target
        self.leds.pop(control, None)
        self.changed = True

    def unbind(self, target):
        for c in [c for c, t in self.bindings.items() if t == target]:
            del self.bindings[c]
            self._light(c, False)
        self.changed = True

    def clear(self):
        for c in list(self.bindings):
            self._light(c, False)
        self.bindings = {}
        self.changed = True

    def to_json(self):
        return {"bummybend": "midi bindings", "version": 1, "bindings": dict(sorted(self.bindings.items()))}

    def from_json(self, data):
        b = data.get("bindings", data)
        self.bindings = {str(k): str(v) for k, v in b.items() if isinstance(v, str) and k.count(":") == 2}
        self.leds.clear()
        self.changed = True

    def save(self, path):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(self.to_json(), indent=1))

    def load(self, path):
        self.from_json(json.loads(path.read_text()))

    # ---- applying messages ------------------------------------------------------

    def process(self, P, act, toggle_fx):
        """Apply queued messages to the patch P. act(name) runs an action; toggle_fx(eid) flips an effect."""
        while True:
            try:
                port, msg, t = self.q.get_nowait()
            except queue.Empty:
                return
            if self.only and port != self.only and self.only in self.ports:
                continue
            if msg.type == "control_change":
                key, val, press = f"cc:{msg.channel + 1}:{msg.control}", msg.value / 127, msg.value >= 64
            elif msg.type == "note_on" and msg.velocity > 0:
                key, val, press = f"note:{msg.channel + 1}:{msg.note}", None, True
            else:
                continue                                  # note off, clock, etc.
            self.last = f"{control_label(key)}" + (f" = {msg.value}" if val is not None else " pressed")
            if self.learning:
                if t < getattr(self, "learn_t", 0):
                    continue                              # moved before the right-click: not this one
                self.bind(key, self.learning)
                self.learned = (self.learning, key)
                self.learning = None
                continue
            target = self.bindings.get(key)
            if not target:
                continue
            if val is not None:
                self.values[key] = val
            if key in self.latched:                       # latched: wait for this control to reach zero
                if val is not None and val <= ZERO:
                    self.latched.discard(key)
                else:
                    continue
            kind, name = target.split(":", 1)
            if kind == "P" and name in P:
                if val is None:
                    P[name] = 0.0 if P[name] > 0 else 1.0
                else:
                    P[name] = round(val, 3)
            elif kind == "T" and name in P:
                if val is None:
                    toggle_fx(name)
                elif press != (P[name] > 0):
                    toggle_fx(name)
            elif kind == "B" and name in P:
                P[name] = (not P[name]) if val is None else press
            elif kind == "A" and press:
                last = getattr(self, "_held", {})
                if val is None or not last.get(key):       # a CC button acts once per press
                    act(name)
            if val is not None:
                self._held = getattr(self, "_held", {})
                self._held[key] = press

    def latch(self, targets):
        """Latch every fader/knob bound to one of `targets`: it does nothing until it is brought back to zero,
        so a control left up doesn't snap an effect straight back on (like the Waaave Pool)."""
        self.latched |= {c for c, t in self.bindings.items()
                         if t in targets and c.startswith("cc:") and self.values.get(c, 1.0) > ZERO}

    def update_lights(self, P):
        """Light each bound button whose target is on (a MIDI Mix lights its MUTE / REC ARM buttons this way)."""
        for control, target in self.bindings.items():
            if not control.startswith("note:"):
                continue
            kind, name = target.split(":", 1)
            on = kind in ("T", "B", "P") and bool(P.get(name, 0))
            if self.leds.get(control) != on:
                self._light(control, on)

    def _light(self, control, on):
        if not control.startswith("note:") or not self.outs:
            return
        _k, ch, num = control.split(":")
        for out in self.outs.values():
            try:
                out.send(mido.Message("note_on", channel=int(ch) - 1, note=int(num), velocity=127 if on else 0))
            except Exception:
                pass
        self.leds[control] = on
