package org.bummybend.app;

import android.view.Surface;
import java.nio.ByteBuffer;

/** The shared Rust core (android/src/lib.rs). */
final class Native {
    static {
        System.loadLibrary("bummybend");
    }

    /** The controls surface was created or resized; null = it is going away. */
    static native void surface(Surface surface, int w, int h, float scale, String dataDir);

    /** The external (HDMI) display's surface; null = unplugged. */
    static native void output(Surface surface, int w, int h);

    /** One frame. Call on the render thread only. */
    static native void render();

    /** The next thing to do: "open\t<target>", "pick", "rescan", "restart", "import", "export", "midi\t<b0>\t<b1>\t<b2>";
     *  null when there is none. */
    static native String poll();

    /** phase: 0 down, 1 move, 2 up, 3 cancel. */
    static native void touch(long id, int phase, float x, float y);

    static native void frameYuv(ByteBuffer y, ByteBuffer u, ByteBuffer v, int yRowStride, int uvRowStride, int uvPixelStride, int w, int h);

    /** Start reading a USB capture card from an open UsbDeviceConnection's file descriptor. Returns a
     *  description of the stream, or "ERROR: why". */
    static native String usbStart(int fd);

    static native void usbStop();

    static native void midi(String port, byte[] data, int offset, int count);

    /** kind: "sources", "midi", "target", "status", "source", "errors", "bindings" (a bindings file's text). */
    static native void info(String kind, String value);

    /** The MIDI bindings as the text of a bindings file. */
    static native String bindings();

    static native String savedTarget();

    static native String selftest();

    private Native() {}
}
