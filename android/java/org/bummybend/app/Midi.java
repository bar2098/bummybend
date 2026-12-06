package org.bummybend.app;

import android.content.Context;
import android.content.pm.PackageManager;
import android.media.midi.MidiDevice;
import android.media.midi.MidiDeviceInfo;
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
            o.from = device.openOutputPort(0);
            if (o.from == null) {
                closeQuietly(o);
                return;
            }
            o.from.connect(new MidiReceiver() {
                @Override
                public void onSend(byte[] msg, int offset, int count, long timestamp) {
                    Native.midi(o.name, msg, offset, count);
                }
            });
            if (info.getInputPortCount() > 0) o.to = device.openInputPort(0);
            open.put(info.getId(), o);
            publish();
        }, handler);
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
        try {
            if (o.from != null) o.from.close();
            if (o.to != null) o.to.close();
            if (o.device != null) o.device.close();
        } catch (IOException e) {
            // already gone
        }
    }
}
