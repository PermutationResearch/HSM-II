package ca.hsm.bterm;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.net.Uri;
import android.os.IBinder;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import org.json.JSONArray;
import org.json.JSONObject;

/** User-started foreground monitoring. Pairing and terminal text never appear in notifications. */
public final class Monitor extends Service {
    static volatile boolean active;
    private final ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
    private final Map<String, String> seen = new HashMap<>();
    private final Logic.Alerts alerts = new Logic.Alerts();
    private long lastBusy = -1;
    private NotificationManager notes;
    private Keep client;
    private String status = "";

    @Override public IBinder onBind(Intent intent) { return null; }

    @Override public void onCreate() {
        notes = getSystemService(NotificationManager.class);
        notes.createNotificationChannel(new NotificationChannel("watch", "Monitoring", NotificationManager.IMPORTANCE_LOW));
    }

    private Notification.Builder note(String channel, String text) {
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, Main.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, channel).setContentTitle(text)
                .setSmallIcon(android.R.drawable.ic_dialog_info).setContentIntent(open);
    }

    private Notification.Action action(String label, String name, String prompt) {
        Intent request = new Intent(this, Monitor.class).setAction(label)
                .setData(new Uri.Builder().scheme("bterm").authority("prompt")
                        .appendPath(name).appendPath(prompt).build());
        PendingIntent action = PendingIntent.getService(this, 0, request,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_ONE_SHOT);
        Notification.Action.Builder builder = new Notification.Action.Builder(null, label, action);
        if (android.os.Build.VERSION.SDK_INT >= 31 && !"Stop".equals(label)) builder.setAuthenticationRequired(true);
        return builder.build();
    }

    private Notification ongoing(String text) {
        return note("watch", text).setOngoing(true).setOnlyAlertOnce(true)
                .addAction(action("Stop", "all", "now")).build();
    }

    @Override public int onStartCommand(Intent intent, int flags, int id) {
        String label = intent.getAction();
        if ("Stop".equals(label)) {
            stopSelf();
        } else if (intent.hasExtra("pair") && !active) {
            startForeground(1, ongoing("Connecting to Keep…"));
            try {
                client = new Keep(intent.getStringExtra("pair"));
                active = true;
                worker.scheduleWithFixedDelay(this::poll, 0, 4, TimeUnit.SECONDS);
            } catch (Exception error) {
                stopSelf();
            }
        } else if (!active) {
            stopSelf();
        } else if ("Allow".equals(label) || "Deny".equals(label)) {
            String name = intent.getData().getPathSegments().get(0);
            String prompt = intent.getData().getLastPathSegment();
            worker.execute(() -> {
                try {
                    client.call("decide", name, ("Allow".equals(label) ? "allow:" : "deny:") + prompt);
                    poll();
                } catch (Exception error) {
                    notes.notify(name, 2, note("agents", "Reply unconfirmed. Check " + name).build());
                }
            });
        }
        return START_NOT_STICKY;
    }

    private void poll() {
        String next;
        try {
            JSONArray sessions = new JSONArray(client.call("sessions", "", ""));
            Map<String, String> current = new HashMap<>();
            AlertPrefs prefs = new AlertPrefs(this);
            long now = android.os.SystemClock.elapsedRealtime() / 1000;
            boolean near = false;
            for (int i = 0; i < sessions.length(); i++) {
                JSONObject session = sessions.getJSONObject(i);
                long idle = session.optLong("desktop_idle_ms", -1);
                if (session.optBoolean("attached") && idle >= 0 && idle < prefs.away * 1000L) near = true;
            }
            int blocked = 0;
            for (int i = 0; i < sessions.length(); i++) {
                JSONObject session = sessions.getJSONObject(i);
                String name = session.getString("name");
                String state = session.optString("state");
                String prompt = session.optString("prompt");
                String revision = state + ":" + prompt;
                current.put(name, revision);
                if ("blocked".equals(state)) blocked++;
                if ("working".equals(state) || "blocked".equals(state)) lastBusy = now;
                boolean focused = Main.visible || (session.optBoolean("attached") && session.optLong("desktop_idle_ms", -1) < 0);
                if (!revision.equals(seen.get(name)) || near || ("blocked".equals(state) && !prefs.attention))
                    notes.cancel(name, 2);
                if (!alerts.due(name, state, prompt, now, near, focused, prefs.delay, prefs.attention, prefs.finished)) continue;
                Notification.Builder alert = note("agents", name + " · " + state).setAutoCancel(true);
                if ("blocked".equals(state)) {
                    if (!prompt.isEmpty()) alert.addAction(action("Allow", name, prompt)).addAction(action("Deny", name, prompt));
                }
                if (active) notes.notify(name, 2, alert.build());
            }
            for (String name : seen.keySet()) if (!current.containsKey(name)) notes.cancel(name, 2);
            alerts.retain(current.keySet());
            seen.clear();
            seen.putAll(current);
            boolean show = prefs.live && (prefs.attention || prefs.finished) && !near && !Main.visible
                    && lastBusy >= 0 && (now == lastBusy || now - lastBusy < prefs.linger);
            next = show ? sessions.length() + " sessions · " + blocked + " waiting" : "Monitoring Keep";
        } catch (Exception error) {
            next = "Keep disconnected · retrying";
        }
        if (active && !status.equals(next)) notes.notify(1, ongoing(next));
        status = next;
    }

    @Override public void onDestroy() {
        active = false;
        worker.shutdownNow();
        notes.cancelAll();
        super.onDestroy();
    }
}
