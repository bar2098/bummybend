package org.bummybend.app;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.database.Cursor;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import java.util.List;

/** One screen: the controls. The picture goes to the preview and, when one is plugged in, an external display. */
public final class MainActivity extends Activity implements SurfaceHolder.Callback {
    private static final int PICK_VIDEO = 1, ASK_CAMERA = 2, IMPORT_BINDINGS = 3, EXPORT_BINDINGS = 4;

    private SurfaceView view;
    private Thread renderThread;
    private volatile boolean rendering;
    private Capture capture;
    private Player player;
    private Midi midi;
    private Output output;
    private Usb usb;
    private String target = "";
    private String pendingCamera;
    private boolean started;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        view = new SurfaceView(this);
        view.getHolder().addCallback(this);
        setContentView(view);
        capture = new Capture(this);
        player = new Player();
        midi = new Midi(this);
        output = new Output(this);
        usb = new Usb(this, new Usb.Listener() {
            @Override
            public void permission(String t, boolean granted) {
                if (granted) openSource(t);
                else Native.info("errors", "USB permission is needed to read the capture card.");
            }

            @Override
            public void changed(String t, boolean attached) {
                sendSources();
                // a capture card that was just plugged in (or re-plugged) becomes the input by itself
                if (attached) openSource(t);
                else if (t.equals(target)) Native.info("errors", "the capture device was unplugged");
            }
        });
    }

    @Override
    public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (!focus) return;
        // hide the status and navigation bars: the whole screen is controls
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = getWindow().getInsetsController();
            if (c != null) {
                c.hide(WindowInsets.Type.systemBars());
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            view.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
    }

    // ---- the controls surface and the render thread ---------------------------------------------

    @Override
    public void surfaceCreated(SurfaceHolder h) {}

    @Override
    public void surfaceChanged(SurfaceHolder h, int format, int w, int height) {
        stopRendering();
        try {
            Native.surface(h.getSurface(), w, height, getResources().getDisplayMetrics().density, getFilesDir().getAbsolutePath());
        } catch (RuntimeException e) {
            // no usable GPU: say so instead of a black screen
            new android.app.AlertDialog.Builder(this).setTitle("bummybend can't run on this device").setMessage(e.getMessage())
                    .setPositiveButton("Close", (d, w2) -> finish()).show();
            return;
        }
        rendering = true;
        renderThread = new Thread(() -> {
            while (rendering) {
                Native.render();
                for (String a = Native.poll(); a != null; a = Native.poll()) {
                    final String action = a;
                    runOnUiThread(() -> handle(action));
                }
            }
        }, "bummybend-render");
        renderThread.start();
        if (!started) {
            started = true;
            midi.start();
            output.start();
            usb.start();
            sendSources();
            applyExtras(getIntent());
            // a USB capture card if one is plugged in; else what was open last time; else a camera
            String saved = Native.savedTarget();
            List<String[]> cards = usb.list(), cams = capture.list();
            if (!cards.isEmpty()) openSource(cards.get(0)[1]);
            else if (saved != null && !saved.isEmpty() && !saved.startsWith("usb:")) openSource(saved);
            else if (!cams.isEmpty()) openSource(cams.get(0)[1]);
        }
    }

    /**
     * Launch options, for automated tests and for setting a device up over adb. Debug builds only
     * (android/build.sh with BUMMY_DEBUG=1): a release build ignores them, so no other app can use them to
     * change the patch or the bindings.
     *   --es patch '{"phaser":1.0,"res":"1280x720"}'   knobs and settings to apply
     *   --es bindings64 BASE64                          a MIDI bindings file (base64 of its text)
     *   --es source file:///path/to/video.mp4           open a source (a video, "usb:...", "cam:...")
     *   --ez selftest true                              run the self-test and log its result
     */
    private void applyExtras(Intent intent) {
        if ((getApplicationInfo().flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) == 0) return;
        String patch = intent.getStringExtra("patch");
        if (patch != null) Native.info("patch", patch);
        String bindings = intent.getStringExtra("bindings64");
        if (bindings != null) {
            try {
                Native.info("bindings", new String(android.util.Base64.decode(bindings, android.util.Base64.DEFAULT), java.nio.charset.StandardCharsets.UTF_8));
            } catch (IllegalArgumentException e) {
                Native.info("status", "bindings64 is not valid base64");
            }
        }
        String source = intent.getStringExtra("source");
        if (source != null) openSource(source);
        if (intent.getBooleanExtra("selftest", false)) new Thread(() -> Native.info("status", Native.selftest())).start();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (started) applyExtras(intent);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder h) {
        stopRendering();
        Native.surface(null, 0, 0, 1f, "");
    }

    private void stopRendering() {
        rendering = false;
        if (renderThread != null) {
            try {
                renderThread.join(2000);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            renderThread = null;
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (started) output.start();
    }

    @Override
    protected void onStop() {
        // give the external display back to Android (it mirrors the device again) while the app is not in front
        output.stop();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        stopRendering();
        capture.close();
        player.close();
        midi.stop();
        output.stop();
        usb.stop();
        super.onDestroy();
    }

    // ---- touch ----------------------------------------------------------------------------------

    @Override
    public boolean onTouchEvent(MotionEvent e) {
        int i = e.getActionIndex();
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                Native.touch(e.getPointerId(i), 0, e.getX(i), e.getY(i));
                break;
            case MotionEvent.ACTION_MOVE:
                for (int k = 0; k < e.getPointerCount(); k++) Native.touch(e.getPointerId(k), 1, e.getX(k), e.getY(k));
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                Native.touch(e.getPointerId(i), 2, e.getX(i), e.getY(i));
                break;
            case MotionEvent.ACTION_CANCEL:
                for (int k = 0; k < e.getPointerCount(); k++) Native.touch(e.getPointerId(k), 3, e.getX(k), e.getY(k));
                break;
            default:
                break;
        }
        return true;
    }

    // ---- what the core asks for -------------------------------------------------------------------

    private void handle(String action) {
        String[] p = action.split("\t");
        switch (p[0]) {
            case "open":
                openSource(p.length > 1 ? p[1] : "");
                break;
            case "pick":
                Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                pick.addCategory(Intent.CATEGORY_OPENABLE);
                pick.setType("video/*");
                startActivityForResult(pick, PICK_VIDEO);
                break;
            case "rescan":
                sendSources();
                break;
            case "restart":
                // live sources pick their mode from the bend resolution; a playing video just keeps playing
                if (target.startsWith("usb:") || target.startsWith("cam:")) openSource(target);
                break;
            case "import": {
                Intent open = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                open.addCategory(Intent.CATEGORY_OPENABLE);
                open.setType("*/*"); // file managers disagree on what type a .json file is
                startActivityForResult(open, IMPORT_BINDINGS);
                break;
            }
            case "export": {
                Intent save = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                save.addCategory(Intent.CATEGORY_OPENABLE);
                save.setType("application/json");
                save.putExtra(Intent.EXTRA_TITLE, "bummybend-midi.json");
                startActivityForResult(save, EXPORT_BINDINGS);
                break;
            }
            case "midi":
                if (p.length == 4) midi.send(new byte[] {(byte) Integer.parseInt(p[1]), (byte) Integer.parseInt(p[2]), (byte) Integer.parseInt(p[3])});
                break;
            default:
                break;
        }
    }

    private void sendSources() {
        StringBuilder b = new StringBuilder();
        for (String[] c : usb.list()) b.append(c[0]).append('\t').append(c[1]).append('\n');
        for (String[] c : capture.list()) b.append(c[0]).append('\t').append(c[1]).append('\n');
        Native.info("sources", b.toString());
    }

    private void openSource(String target) {
        this.target = target;
        capture.close();
        player.close();
        usb.close();
        Native.info("errors", "");
        Native.info("target", target);
        if (target.isEmpty()) return;
        try {
            // Android only lets an app touch a camera or a USB video device once the camera permission is granted
            if ((target.startsWith("usb:") || target.startsWith("cam:")) && checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
                pendingCamera = target;
                Native.info("source", "waiting for permission");
                requestPermissions(new String[] {Manifest.permission.CAMERA}, ASK_CAMERA);
                return;
            }
            if (target.startsWith("usb:")) {
                String desc = usb.open(target);
                Native.info("source", desc == null ? "waiting for USB permission" : desc);
            } else if (target.startsWith("cam:")) {
                Native.info("source", capture.open(target.substring(4)));
            } else {
                Uri uri = Uri.parse(target);
                Native.info("source", name(uri) + "  " + player.open(this, uri));
            }
        } catch (Exception e) {
            Native.info("errors", String.valueOf(e.getMessage()));
        }
    }

    private String name(Uri uri) {
        try (Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) return c.getString(0);
        } catch (RuntimeException e) {
            // no name available
        }
        return "video";
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] permissions, int[] results) {
        if (code != ASK_CAMERA || pendingCamera == null) return;
        String target = pendingCamera;
        pendingCamera = null;
        if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) {
            openSource(target);
        } else {
            Native.info("errors", "Android needs the camera permission for capture cards and cameras. Allow it in Settings > Apps > bummybend.");
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        if (result != RESULT_OK || data == null || data.getData() == null) return;
        Uri uri = data.getData();
        if (code == IMPORT_BINDINGS) {
            try (java.io.InputStream in = getContentResolver().openInputStream(uri)) {
                java.io.ByteArrayOutputStream text = new java.io.ByteArrayOutputStream();
                byte[] buf = new byte[8192];
                // a bindings file is a few kilobytes: refuse anything that clearly is not one
                for (int n; (n = in.read(buf)) > 0 && text.size() < 1 << 20; ) text.write(buf, 0, n);
                Native.info("bindings", text.toString("UTF-8"));
            } catch (java.io.IOException | RuntimeException e) {
                Native.info("status", "could not read that file: " + e.getMessage());
            }
            return;
        }
        if (code == EXPORT_BINDINGS) {
            try (java.io.OutputStream out = getContentResolver().openOutputStream(uri)) {
                out.write(Native.bindings().getBytes(java.nio.charset.StandardCharsets.UTF_8));
                Native.info("status", "exported the MIDI bindings");
            } catch (java.io.IOException | RuntimeException e) {
                Native.info("status", "could not write that file: " + e.getMessage());
            }
            return;
        }
        if (code != PICK_VIDEO) return;
        try {
            // keep access across restarts, so the video is still there next time
            getContentResolver().takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (SecurityException e) {
            // this provider does not offer it: the video works until the app closes
        }
        openSource(uri.toString());
    }
}
