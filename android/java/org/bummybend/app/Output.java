package org.bummybend.app;

import android.app.Activity;
import android.app.Presentation;
import android.content.Context;
import android.hardware.display.DisplayManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Display;
import android.view.SurfaceHolder;
import android.view.SurfaceView;

/**
 * The clean output picture, fullscreen on an external display (HDMI through a USB-C dock) whenever one is
 * plugged in. Without it Android would only mirror the phone's screen, controls and all.
 */
final class Output implements DisplayManager.DisplayListener {
    private final Activity activity;
    private final DisplayManager manager;
    private Presentation shown;

    Output(Activity activity) {
        this.activity = activity;
        manager = (DisplayManager) activity.getSystemService(Context.DISPLAY_SERVICE);
    }

    private boolean listening;

    void start() {
        if (!listening) manager.registerDisplayListener(this, new Handler(Looper.getMainLooper()));
        listening = true;
        refresh();
    }

    void stop() {
        if (listening) manager.unregisterDisplayListener(this);
        listening = false;
        hide();
    }

    private void hide() {
        if (shown != null) {
            try {
                shown.dismiss();
            } catch (RuntimeException e) {
                // the display is already gone
            }
            shown = null;
        }
    }

    private void refresh() {
        Display[] external = manager.getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION);
        Display want = external.length > 0 ? external[0] : null;
        if (shown != null && (want == null || shown.getDisplay().getDisplayId() != want.getDisplayId())) hide();
        if (want == null || shown != null) return;
        shown = new Presentation(activity, want) {
            @Override
            protected void onCreate(Bundle state) {
                super.onCreate(state);
                SurfaceView view = new SurfaceView(getContext());
                view.getHolder().addCallback(new SurfaceHolder.Callback() {
                    @Override
                    public void surfaceCreated(SurfaceHolder h) {}

                    @Override
                    public void surfaceChanged(SurfaceHolder h, int format, int w, int height) {
                        Native.output(h.getSurface(), w, height);
                    }

                    @Override
                    public void surfaceDestroyed(SurfaceHolder h) {
                        Native.output(null, 0, 0);
                    }
                });
                setContentView(view);
            }
        };
        try {
            shown.show();
        } catch (RuntimeException e) {
            shown = null; // the display went away between the listing and now
        }
    }

    @Override
    public void onDisplayAdded(int id) {
        refresh();
    }

    @Override
    public void onDisplayRemoved(int id) {
        refresh();
    }

    @Override
    public void onDisplayChanged(int id) {}
}
