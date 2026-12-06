package org.bummybend.app;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.Build;
import java.util.ArrayList;
import java.util.List;

/**
 * USB capture cards and webcams, read straight from the USB device (the core speaks USB Video Class to
 * them). Android only lets an app use a USB device after the user allows it once.
 */
final class Usb {
    interface Listener {
        /** The user answered the permission question for the device that was being opened. */
        void permission(String target, boolean granted);

        /** A video device was plugged in or unplugged. */
        void changed(String target, boolean attached);
    }

    private static final String ACTION_PERMISSION = "org.bummybend.app.USB_PERMISSION";
    private final Context ctx;
    private final UsbManager manager;
    private final Listener listener;
    private UsbDeviceConnection connection;
    private String asking;

    private final BroadcastReceiver receiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent intent) {
            String action = intent.getAction();
            if (ACTION_PERMISSION.equals(action)) {
                String target = asking;
                asking = null;
                if (target != null) listener.permission(target, intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false));
                return;
            }
            UsbDevice d = Build.VERSION.SDK_INT >= 33 ? intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice.class) : legacyDevice(intent);
            if (d != null && isVideo(d)) listener.changed("usb:" + d.getDeviceName(), UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action));
        }
    };

    @SuppressWarnings("deprecation")
    private static UsbDevice legacyDevice(Intent intent) {
        return intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
    }

    Usb(Context ctx, Listener listener) {
        this.ctx = ctx;
        this.listener = listener;
        manager = (UsbManager) ctx.getSystemService(Context.USB_SERVICE);
    }

    void start() {
        IntentFilter f = new IntentFilter(ACTION_PERMISSION);
        f.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        f.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        if (Build.VERSION.SDK_INT >= 33) ctx.registerReceiver(receiver, f, Context.RECEIVER_NOT_EXPORTED);
        else ctx.registerReceiver(receiver, f);
    }

    void stop() {
        close();
        try {
            ctx.unregisterReceiver(receiver);
        } catch (IllegalArgumentException e) {
            // never registered
        }
    }

    private static boolean isVideo(UsbDevice d) {
        for (int i = 0; i < d.getInterfaceCount(); i++) {
            if (d.getInterface(i).getInterfaceClass() == UsbConstants.USB_CLASS_VIDEO) return true;
        }
        return false;
    }

    /** {label, target} for every plugged-in USB video device. */
    List<String[]> list() {
        List<String[]> out = new ArrayList<>();
        if (manager == null) return out;
        for (UsbDevice d : manager.getDeviceList().values()) {
            if (!isVideo(d)) continue;
            String name = d.getProductName();
            out.add(new String[] {"USB capture: " + (name == null || name.isEmpty() ? d.getDeviceName() : name), "usb:" + d.getDeviceName()});
        }
        return out;
    }

    /**
     * Open a device ("usb:/dev/bus/usb/001/002"). Returns a description of the stream; null if the user is being
     * asked for permission (the listener hears the answer); throws with the reason if it can't be opened.
     */
    String open(String target) throws Exception {
        close();
        UsbDevice device = manager == null ? null : manager.getDeviceList().get(target.substring(4));
        if (device == null) throw new Exception("that USB device is not plugged in");
        if (!manager.hasPermission(device)) {
            asking = target;
            Intent answer = new Intent(ACTION_PERMISSION).setPackage(ctx.getPackageName());
            int flags = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
            manager.requestPermission(device, PendingIntent.getBroadcast(ctx, 0, answer, flags));
            return null;
        }
        connection = manager.openDevice(device);
        if (connection == null) throw new Exception("Android would not open the USB device");
        // take the video interfaces away from any system driver holding them
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            if (device.getInterface(i).getInterfaceClass() == UsbConstants.USB_CLASS_VIDEO) connection.claimInterface(device.getInterface(i), true);
        }
        String result = Native.usbStart(connection.getFileDescriptor());
        if (result == null || result.startsWith("ERROR: ")) {
            close();
            throw new Exception(result == null ? "the capture device would not start" : result.substring(7));
        }
        return result;
    }

    void close() {
        Native.usbStop();
        if (connection != null) connection.close();
        connection = null;
    }
}
