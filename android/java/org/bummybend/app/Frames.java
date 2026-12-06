package org.bummybend.app;

import android.media.Image;
import android.media.ImageReader;

/** Hands YUV frames from a camera or a video decoder to the core. */
final class Frames implements ImageReader.OnImageAvailableListener {
    @Override
    public void onImageAvailable(ImageReader reader) {
        Image img;
        try {
            img = reader.acquireLatestImage();
        } catch (IllegalStateException e) {
            return; // the reader is being closed
        }
        if (img == null) return;
        try {
            Image.Plane[] p = img.getPlanes();
            if (p.length >= 3) {
                Native.frameYuv(p[0].getBuffer(), p[1].getBuffer(), p[2].getBuffer(), p[0].getRowStride(),
                        p[1].getRowStride(), p[1].getPixelStride(), img.getWidth(), img.getHeight());
            }
        } finally {
            img.close();
        }
    }
}
