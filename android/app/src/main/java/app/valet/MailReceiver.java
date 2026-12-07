package app.valet;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * A look for new mail and at the alarms (every quarter of an hour, the phone
 * asleep too), or a notification's "Mark as read".
 */
public class MailReceiver extends BroadcastReceiver {
    static final String CHECK = "app.valet.MAIL";
    static final String READ = "app.valet.READ";

    @Override
    public void onReceive(Context c, Intent intent) {
        PendingResult done = goAsync();
        Context app = c.getApplicationContext();
        new Thread(() -> {
            try {
                if (READ.equals(intent.getAction())) Mail.markRead(app, intent.getLongExtra("message", 0), intent.getStringExtra("tag"));
                else {
                    // Its connection kept (started again, or found dead while the phone slept).
                    LinkService.keep(app, false);
                    Mail.check(app);
                    // An event added or moved elsewhere rings here within the quarter of an hour.
                    Alarms.refresh(app);
                }
            } finally {
                done.finish();
            }
        }).start();
    }
}
