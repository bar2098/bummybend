package org.bummybend.app;

import android.content.Context;
import android.graphics.ImageFormat;
import android.media.ImageReader;
import android.media.MediaMetadataRetriever;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Handler;
import android.os.HandlerThread;

/** A video file, decoded by the phone's own decoder and looped in real time. */
final class Player {
    private MediaPlayer player;
    private ImageReader reader;
    private HandlerThread thread;

    /** Returns a description ("1920x1080 video") or throws with the reason. */
    String open(Context ctx, Uri uri) throws Exception {
        close();
        int w, h;
        MediaMetadataRetriever meta = new MediaMetadataRetriever();
        try {
            meta.setDataSource(ctx, uri);
            w = Integer.parseInt(meta.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH));
            h = Integer.parseInt(meta.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT));
        } catch (RuntimeException e) {
            throw new Exception("not a video this phone can read");
        } finally {
            meta.release();
        }
        thread = new HandlerThread("bummybend-video");
        thread.start();
        reader = ImageReader.newInstance(w, h, ImageFormat.YUV_420_888, 3);
        reader.setOnImageAvailableListener(new Frames(), new Handler(thread.getLooper()));
        player = new MediaPlayer();
        player.setDataSource(ctx, uri);
        player.setSurface(reader.getSurface());
        player.setLooping(true);
        player.setVolume(0f, 0f);
        player.setOnPreparedListener(MediaPlayer::start);
        player.setOnErrorListener((mp, what, extra) -> {
            Native.info("errors", "video playback error " + what);
            return true;
        });
        player.prepareAsync();
        return w + "x" + h + " video";
    }

    void close() {
        if (player != null) {
            try {
                player.stop();
            } catch (IllegalStateException e) {
                // never started
            }
            player.release();
        }
        if (reader != null) reader.close();
        if (thread != null) thread.quitSafely();
        player = null;
        reader = null;
        thread = null;
    }
}
