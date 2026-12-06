package org.bummybend.app;

import android.content.Context;
import android.content.pm.PackageManager;
import android.media.midi.MidiDevice;
import android.media.midi.MidiDeviceInfo;
import android.media.midi.MidiDeviceStatus;
import android.media.midi.MidiInputPort;
import android.media.midi.MidiManager;
import android.media.midi.MidiOutputPort;
import android.media.midi.MidiReceiver;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.Map;

/** Every connected MIDI controller: its messages go to the core, and button lights go back to it. */
final class Midi {
    private static final class Open {
        String name;
        MidiDevice device;
        MidiOutputPort from; // "output port" = messages coming out of the controller
        MidiInputPort to;
    }

    private final MidiManager manager;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Map<Integer, Open> open = new LinkedHashMap<>();
    private final MidiManager.DeviceCallback callback = new MidiManager.DeviceCallback() {
        @Override
        public void onDeviceAdded(MidiDeviceInfo info) {
            add(info);
        }

        @Override
        public void onDeviceRemoved(MidiDeviceInfo info) {
            Open o = open.remove(info.getId());
            if (o != null) closeQuietly(o);
            publish();
        }

        @Override
        public void onDeviceStatusChanged(MidiDeviceStatus status) {
            // Android closes the port we listen on, for good and without a word, if this app is ever slow to
            // read from it. Nobody listening to a controller we hold open means that happened: listen again.
            MidiDeviceInfo info = status.getDeviceInfo();
            Open o = open.get(info.getId());
            if (o == null || info.getOutputPortCount() == 0 || status.getOutputPortOpenCount(0) > 0) return;
            if (listen(o)) Native.info("status", "MIDI: " + o.name + " was reconnected");
        }
    };

    Midi(Context ctx) {
        boolean has = ctx.getPackageManager().hasSystemFeature(PackageManager.FEATURE_MIDI);
        manager = has ? (MidiManager) ctx.getSystemService(Context.MIDI_SERVICE) : null;
    }

    @SuppressWarnings("deprecation")
    void start() {
        if (manager == null) return;
        manager.registerDeviceCallback(callback, handler);
        for (MidiDeviceInfo info : manager.getDevices()) add(info);
    }

    void stop() {
        if (manager == null) return;
        manager.unregisterDeviceCallback(callback);
        for (Open o : open.values()) closeQuietly(o);
        open.clear();
    }

    private void add(final MidiDeviceInfo info) {
        if (info.getOutputPortCount() == 0 || open.containsKey(info.getId())) return;
        manager.openDevice(info, device -> {
            if (device == null) return;
            final Open o = new Open();
            Bundle p = info.getProperties();
            String name = p.getString(MidiDeviceInfo.PROPERTY_PRODUCT);
            if (name == null || name.isEmpty()) name = p.getString(MidiDeviceInfo.PROPERTY_NAME);
            o.name = name == null || name.isEmpty() ? "MIDI " + info.getId() : name;
            o.device = device;
            if (!listen(o)) {
                closeQuietly(o);
                return;
            }
            if (info.getInputPortCount() > 0) o.to = device.openInputPort(0);
            open.put(info.getId(), o);
            publish();
        }, handler);
    }

    /** Open (or open again) the port the controller's messages come out of. */
    private boolean listen(final Open o) {
        if (o.from != null) {
            try {
                o.from.close();
            } catch (IOException e) {
                // already closed by the system
            }
        }
        o.from = o.device.openOutputPort(0);
        if (o.from == null) return false;
        o.from.connect(new MidiReceiver() {
            @Override
            public void onSend(byte[] msg, int offset, int count, long timestamp) {
                Native.midi(o.name, msg, offset, count); // only queues the bytes: this thread must never wait
            }
        });
        return true;
    }

    private void publish() {
        StringBuilder names = new StringBuilder();
        for (Open o : open.values()) names.append(o.name).append('\n');
        Native.info("midi", names.toString());
    }

    /** Send a 3-byte message (a button light) to every controller. */
    void send(byte[] msg) {
        for (Open o : open.values()) {
            if (o.to == null) continue;
            try {
                o.to.send(msg, 0, msg.length);
            } catch (IOException e) {
                // unplugged mid-send
            }
        }
    }

    private static void closeQuietly(Open o) {
        for (java.io.Closeable c : new java.io.Closeable[] {o.from, o.to, o.device}) {
            try {
                if (c != null) c.close();
            } catch (IOException e) {
                // already gone; the others still get closed
            }
        }
    }
}
