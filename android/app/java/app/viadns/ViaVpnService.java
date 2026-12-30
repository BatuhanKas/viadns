package app.viadns;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.net.VpnService;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.util.Log;

public final class ViaVpnService extends VpnService {
    static final String ACTION_STOP = "app.viadns.STOP";

    /** Must match the values in {@code tunnel.rs}. */
    private static final int MTU = 1500;
    private static final String DNS_ADDRESS = "10.111.222.2";

    private static final String CHANNEL = "status";
    private static final int NOTIFICATION_ID = 1;

    private static volatile boolean running;
    private static volatile Runnable listener;

    static boolean isRunning() {
        return running;
    }

    static void setListener(Runnable onChange) {
        listener = onChange;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            shutDown();
            return START_NOT_STICKY;
        }
        showNotification();
        if (!running && !connect()) {
            shutDown();
            return START_NOT_STICKY;
        }
        return START_STICKY;
    }

    @Override
    public void onRevoke() {
        shutDown();
    }

    @Override
    public void onDestroy() {
        disconnect();
        super.onDestroy();
    }

    private boolean connect() {
        try {
            Builder builder = new Builder()
                    .setSession("ViaDNS")
                    .setMtu(MTU)
                    .addAddress("10.111.222.1", 30)
                    .addRoute("0.0.0.0", 0)
                    .addDnsServer(DNS_ADDRESS)
                    // The engine's own connections must not loop back into the tunnel.
                    .addDisallowedApplication(getPackageName());
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                builder.setMetered(false);
            }
            ParcelFileDescriptor tun = builder.establish();
            if (tun == null) {
                return false;
            }
            setRunning(Engine.start(tun.detachFd()));
        } catch (PackageManager.NameNotFoundException | RuntimeException e) {
            Log.e("viadns", "failed to establish the VPN interface", e);
        }
        return running;
    }

    private void disconnect() {
        if (running) {
            Engine.stop();
            setRunning(false);
        }
    }

    private void shutDown() {
        disconnect();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    private static void setRunning(boolean value) {
        running = value;
        Runnable onChange = listener;
        if (onChange != null) {
            onChange.run();
        }
    }

    private void showNotification() {
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(CHANNEL, "Status", NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(
                this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stop = PendingIntent.getService(
                this, 0, new Intent(this, ViaVpnService.class).setAction(ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE);
        Notification notification = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_status)
                .setContentTitle("ViaDNS is on")
                .setContentIntent(open)
                .addAction(new Notification.Action.Builder(null, "Turn off", stop).build())
                .setOngoing(true)
                .build();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(NOTIFICATION_ID, notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SYSTEM_EXEMPTED);
        } else {
            startForeground(NOTIFICATION_ID, notification);
        }
    }
}
