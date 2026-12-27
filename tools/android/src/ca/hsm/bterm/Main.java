package ca.hsm.bterm;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.HashMap;
import java.util.Map;

/** The sessions of a computer, in the page `keep serve` answers with. */
public final class Main extends Activity {
    static volatile boolean visible;
    private Logic.Alerts alerts = new Logic.Alerts();

    @Override protected void onResume() { super.onResume(); visible = true; }
    @Override protected void onPause() { visible = false; super.onPause(); }
    private WebView web;
    private String paired;
    private String waiting = "";
    private boolean connecting;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        NotificationManager notes = getSystemService(NotificationManager.class);
        notes.createNotificationChannel(new NotificationChannel("agents", "Agents that need you", NotificationManager.IMPORTANCE_DEFAULT));
        if (Build.VERSION.SDK_INT >= 33) requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 0);
        paired = getSharedPreferences("Main", MODE_PRIVATE).getString("address", null);
        take(getIntent());
        show();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (take(intent)) show();
    }

    /** A shared address pairs; other shared text is typed into the session in view. */
    private boolean take(Intent intent) {
        if (!Intent.ACTION_SEND.equals(intent.getAction())) return false;
        String text = intent.getStringExtra(Intent.EXTRA_TEXT);
        String address = Logic.address(text);
        if (address != null) {
            confirm(address);
            return true;
        }
        waiting = Logic.typed(text);
        if (web != null) hand();
        return false;
    }

    private void confirm(String address) {
        new android.app.AlertDialog.Builder(this)
                .setTitle("Pair this computer?")
                .setMessage(Logic.destinations(address))
                .setPositiveButton("Pair", (dialog, which) -> connect(address))
                .setNegativeButton("Cancel", null).show();
    }

    private void connect(String address) {
        if (connecting) return;
        if (!Logic.invitation(address)) {
            pair(address);
            return;
        }
        connecting = true;
        // Redeem natively so an HTTP page never receives the one-use invitation.
        new Thread(() -> {
            try {
                String link = Logic.redeem(address, route -> new Keep(route).call("pair", "", ""));
                new Keep(link).call("sessions", "", "");
                runOnUiThread(() -> {
                    connecting = false;
                    if (!isDestroyed() && !isFinishing()) pair(link);
                });
            } catch (Exception error) {
                runOnUiThread(() -> {
                    connecting = false;
                    android.widget.Toast.makeText(this, "Check your connection and request a new pairing code.",
                            android.widget.Toast.LENGTH_LONG).show();
                });
            }
        }, "keep-pair").start();
    }

    private void pair(String address) {
        if (web != null) {
            web.destroy();
            web = null;
        }
        stopService(new Intent(this, Monitor.class));
        paired = address;
        alerts = new Logic.Alerts();
        getSharedPreferences("Main", MODE_PRIVATE).edit().putString("address", address).apply();
        show();
    }

    private void show() {
        if (paired == null) {
            ask();
            return;
        }
        web = new WebView(this);
        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        web.addJavascriptInterface(new Bridge(), "HsmApp");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                // No other page is opened in a view that has the bridge.
                return !Logic.ofMachine(request.getUrl().toString(), paired);
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                hand();
            }
        });
        web.loadUrl(paired);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        Button watch = new Button(this);
        watch.setText(Monitor.active ? "Stop background alerts" : "Monitor while away");
        watch.setOnClickListener(v -> {
            Intent monitor = new Intent(this, Monitor.class);
            if (Monitor.active) {
                stopService(monitor);
                watch.setText("Monitor while away");
            } else {
                startForegroundService(monitor.putExtra("pair", paired));
                watch.setText("Stop background alerts");
            }
        });
        LinearLayout controls = new LinearLayout(this);
        controls.addView(watch, new LinearLayout.LayoutParams(0, -2, 1));
        Button settingsButton = new Button(this);
        settingsButton.setText("Alerts");
        settingsButton.setOnClickListener(v -> new AlertPrefs(this).show(this, paired));
        controls.addView(settingsButton);
        column.addView(controls);
        column.addView(web, new LinearLayout.LayoutParams(-1, 0, 1));
        setContentView(column);
    }

    private void ask() {
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setGravity(Gravity.CENTER);
        column.setPadding(48, 48, 48, 48);
        TextView how = new TextView(this);
        how.setText("Run `keep serve --pair --listen ADDRESS:PORT` on your computer, then scan its code with the camera and share the link here, or paste it.");
        EditText field = new EditText(this);
        field.setSingleLine();
        field.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD);
        Button go = new Button(this);
        go.setText("Pair");
        go.setOnClickListener(v -> {
            String address = Logic.address(field.getText().toString());
            if (address == null) {
                field.setError("Not an address of a shared terminal");
                return;
            }
            confirm(address);
        });
        column.addView(how);
        column.addView(field);
        column.addView(go);
        setContentView(column);
    }

    /** Gives the page what was shared, for the person to read before sending Enter. */
    private void hand() {
        if (waiting.isEmpty()) return;
        String quoted = org.json.JSONObject.quote(waiting);
        waiting = "";
        web.evaluateJavascript("window.hsmShared && hsmShared(" + quoted + ")", null);
    }

    @Override
    public void onBackPressed() {
        // Back from the sessions asks which computer again.
        if (web != null) {
            stopService(new Intent(this, Monitor.class));
            getSharedPreferences("Main", MODE_PRIVATE).edit().remove("address").apply();
            getSystemService(NotificationManager.class).cancelAll();
            web.destroy();
            web = null;
            paired = null;
            ask();
        } else {
            super.onBackPressed();
        }
    }

    private final class Bridge {
        @JavascriptInterface
        public void sessions(String lines) {
            runOnUiThread(() -> {
                NotificationManager notes = getSystemService(NotificationManager.class);
                PendingIntent open = PendingIntent.getActivity(Main.this, 0, new Intent(Main.this, Main.class), PendingIntent.FLAG_IMMUTABLE);
                if (Monitor.active || web == null) return;
                AlertPrefs prefs = new AlertPrefs(Main.this);
                long now = android.os.SystemClock.elapsedRealtime() / 1000;
                Map<String, String[]> current = new HashMap<>();
                boolean near = false;
                for (String line : lines.split("\n")) {
                    String[] fields = line.split("\t", -1);
                    if (fields.length < 2) continue;
                    current.put(fields[0], fields);
                    if (fields.length > 3) {
                        try {
                            long idle = Long.parseLong(fields[3]);
                            if (idle >= 0 && idle < prefs.away * 1000L) near = true;
                        } catch (NumberFormatException ignored) {}
                    }
                }
                alerts.retain(current.keySet());
                for (String[] fields : current.values()) {
                    if (!alerts.due(fields[0], fields[1], fields.length > 2 ? fields[2] : "", now, near,
                            visible, prefs.delay, prefs.attention, prefs.finished)) continue;
                    String line = fields[0] + " · " + fields[1];
                    notes.notify(line.hashCode(), new Notification.Builder(Main.this, "agents")
                            .setSmallIcon(android.R.drawable.ic_dialog_info)
                            .setContentTitle(line)
                            .setContentIntent(open)
                            .setAutoCancel(true)
                            .build());
                }
            });
        }

        /** The share sheet, for what is on the screen of a session. */
        @JavascriptInterface
        public void share(String text) {
            Intent send = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text);
            startActivity(Intent.createChooser(send, "Share"));
        }
    }
}
