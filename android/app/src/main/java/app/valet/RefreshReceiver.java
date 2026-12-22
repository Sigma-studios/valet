package app.valet;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.UserManager;

/**
 * After a restart, an update, a time change, and every few hours: alarms
 * again, the looks for new mail, the connection to valet. After a restart
 * it's called twice: before the phone is first unlocked, when only the
 * alarms can be seen to (from the list kept), and after.
 */
public class RefreshReceiver extends BroadcastReceiver {
    static final String PERIODIC = "app.valet.REFRESH";

    @Override
    public void onReceive(Context c, Intent intent) {
        PendingResult done = goAsync();
        Context app = c.getApplicationContext();
        new Thread(() -> {
            try {
                String action = intent.getAction() == null ? "" : intent.getAction();
                if (action.equals(Intent.ACTION_LOCKED_BOOT_COMPLETED) || action.equals(Intent.ACTION_BOOT_COMPLETED)) Alarms.started(app);
                if (!app.getSystemService(UserManager.class).isUserUnlocked()) {
                    Alarms.again(app);
                    return;
                }
                Alarms.refresh(app);
                Mail.schedule(app);
                LinkService.keep(app, false);
            } finally {
                done.finish();
            }
        }).start();
    }
}
