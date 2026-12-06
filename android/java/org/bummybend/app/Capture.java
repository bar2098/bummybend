package org.bummybend.app;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Range;
import android.util.Size;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Live video through Android's camera system: the phone's own cameras, and USB capture cards / webcams on
 * phones that expose them as an "external" camera.
 */
final class Capture {
    private final CameraManager manager;
    private HandlerThread thread;
    private Handler handler;
    private CameraDevice camera;
    private CameraCaptureSession session;
    private ImageReader reader;

    Capture(Context ctx) {
        manager = (CameraManager) ctx.getSystemService(Context.CAMERA_SERVICE);
    }

    /** {label, target} for every camera, external (USB) ones first. */
    List<String[]> list() {
        List<String[]> ext = new ArrayList<>(), own = new ArrayList<>();
        try {
            for (String id : manager.getCameraIdList()) {
                Integer facing = manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_EXTERNAL) {
                    ext.add(new String[] {"USB video (camera " + id + ")", "cam:" + id});
                } else {
                    boolean front = facing != null && facing == CameraCharacteristics.LENS_FACING_FRONT;
                    own.add(new String[] {(front ? "Front camera " : "Back camera ") + id, "cam:" + id});
                }
            }
        } catch (CameraAccessException | RuntimeException e) {
            // no camera service on this device
        }
        ext.addAll(own);
        return ext;
    }

    /** Open a camera. Returns a description ("1920x1080 up to 60 fps") or throws with the reason. */
    @SuppressLint("MissingPermission")
    String open(String id) throws Exception {
        close();
        CameraCharacteristics ch = manager.getCameraCharacteristics(id);
        StreamConfigurationMap map = ch.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        if (map == null) throw new Exception("camera " + id + " has no video modes");
        // 1920x1080 if it has it, else the biggest mode that is not larger than that
        Size best = null;
        for (Size s : map.getOutputSizes(ImageFormat.YUV_420_888)) {
            if (s.getWidth() == 1920 && s.getHeight() == 1080) {
                best = s;
                break;
            }
            long a = (long) s.getWidth() * s.getHeight();
            if (a <= 1920L * 1080 && (best == null || a > (long) best.getWidth() * best.getHeight())) best = s;
        }
        if (best == null) throw new Exception("camera " + id + " has no usable video size");
        // the fastest frame rate it offers
        Range<Integer> fps = null;
        Range<Integer>[] ranges = ch.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES);
        if (ranges != null) {
            for (Range<Integer> r : ranges) {
                if (fps == null || r.getUpper() > fps.getUpper() || (r.getUpper().equals(fps.getUpper()) && r.getLower() > fps.getLower())) fps = r;
            }
        }
        thread = new HandlerThread("bummybend-camera");
        thread.start();
        handler = new Handler(thread.getLooper());
        reader = ImageReader.newInstance(best.getWidth(), best.getHeight(), ImageFormat.YUV_420_888, 3);
        reader.setOnImageAvailableListener(new Frames(), handler);
        final Range<Integer> useFps = fps;
        manager.openCamera(id, new CameraDevice.StateCallback() {
            @Override
            public void onOpened(CameraDevice dev) {
                camera = dev;
                try {
                    final CaptureRequest.Builder req = dev.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
                    req.addTarget(reader.getSurface());
                    if (useFps != null) req.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, useFps);
                    dev.createCaptureSession(Collections.singletonList(reader.getSurface()), new CameraCaptureSession.StateCallback() {
                        @Override
                        public void onConfigured(CameraCaptureSession s) {
                            session = s;
                            try {
                                s.setRepeatingRequest(req.build(), null, handler);
                            } catch (CameraAccessException | IllegalStateException e) {
                                Native.info("errors", "camera: " + e.getMessage());
                            }
                        }

                        @Override
                        public void onConfigureFailed(CameraCaptureSession s) {
                            Native.info("errors", "the camera would not start");
                        }
                    }, handler);
                } catch (CameraAccessException | IllegalStateException e) {
                    Native.info("errors", "camera: " + e.getMessage());
                }
            }

            @Override
            public void onDisconnected(CameraDevice dev) {
                Native.info("errors", "the camera was disconnected");
                dev.close();
            }

            @Override
            public void onError(CameraDevice dev, int error) {
                Native.info("errors", "camera error " + error);
                dev.close();
            }
        }, handler);
        return best.getWidth() + "x" + best.getHeight() + (fps != null ? " up to " + fps.getUpper() + " fps" : "");
    }

    void close() {
        try {
            if (session != null) session.close();
        } catch (RuntimeException e) {
            // already closed
        }
        if (camera != null) camera.close();
        if (reader != null) reader.close();
        if (thread != null) thread.quitSafely();
        session = null;
        camera = null;
        reader = null;
        thread = null;
    }
}
