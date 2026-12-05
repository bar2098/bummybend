"""MIDI bindings without hardware: learn, knobs, buttons, KILL ALL latching."""
import time
import unittest

import mido

from bummybend.midi import Midi


def cc(n, v):
    return mido.Message("control_change", channel=0, control=n, value=v)


def note(n):
    return mido.Message("note_on", channel=0, note=n, velocity=127)


class MidiLogic(unittest.TestCase):
    def setUp(self):
        self.m = Midi(watch=False)
        self.P = {"phaser": 0.0, "drift": False}
        self.actions = []

    def send(self, *msgs):
        for msg in msgs:
            self.m.q.put(("ctl", msg, time.monotonic()))
        self.m.process(self.P, self.actions.append, lambda eid: self.P.__setitem__(eid, 0.0 if self.P[eid] else 1.0))

    def test_learn_ignores_messages_from_before_the_click(self):
        self.m.q.put(("ctl", cc(16, 40), time.monotonic() - 1))     # moved before right-click
        self.m.learn("P:phaser")
        self.send(cc(19, 10))
        self.assertEqual(self.m.bindings, {"cc:1:19": "P:phaser"})

    def test_fader_sets_value_and_button_toggles(self):
        self.m.bind("cc:1:19", "P:phaser")
        self.m.bind("note:1:3", "B:drift")
        self.m.bind("note:1:1", "A:kill")
        self.send(cc(19, 127))
        self.assertEqual(self.P["phaser"], 1.0)
        self.send(note(3))
        self.assertTrue(self.P["drift"])
        self.send(note(1))
        self.assertEqual(self.actions, ["kill"])

    def test_latched_fader_waits_for_zero(self):
        self.m.bind("cc:1:19", "P:phaser")
        self.send(cc(19, 100))
        self.P["phaser"] = 0.0                    # KILL ALL
        self.m.latch({"P:phaser"})
        self.send(cc(19, 90))
        self.assertEqual(self.P["phaser"], 0.0)   # still latched
        self.send(cc(19, 1), cc(19, 64))
        self.assertAlmostEqual(self.P["phaser"], 64 / 127, places=2)

    def test_fader_already_at_zero_is_not_latched(self):
        self.m.bind("cc:1:19", "P:phaser")
        self.send(cc(19, 0))
        self.m.latch({"P:phaser"})
        self.assertFalse(self.m.latched)


if __name__ == "__main__":
    unittest.main()
