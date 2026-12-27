package ca.hsm.bterm;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.widget.ArrayAdapter;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;
import java.util.Arrays;

/** One preference store shared by the terminal and background monitor. */
final class AlertPrefs {
    final boolean attention, finished, live;
    final int delay, away, linger;
    private final SharedPreferences prefs;

    AlertPrefs(Context context) {
        prefs = context.getSharedPreferences("alerts", Context.MODE_PRIVATE);
        attention = prefs.getBoolean("attention", true);
        finished = prefs.getBoolean("finished", false);
        live = prefs.getBoolean("live", true);
        delay = prefs.getInt("delay", 30);
        away = prefs.getInt("away", 60);
        linger = prefs.getInt("linger", 180);
    }

    private CheckBox toggle(LinearLayout form, String title, boolean value) {
        CheckBox check = new CheckBox(form.getContext());
        check.setText(title);
        check.setChecked(value);
        form.addView(check);
        return check;
    }

    private Spinner seconds(LinearLayout form, String title, int value) {
        TextView label = new TextView(form.getContext());
        label.setText(title);
        form.addView(label);
        Spinner field = new Spinner(form.getContext());
        Integer[] choices = {0, 15, 30, 60, 120, 180, 300};
        ArrayAdapter<Integer> adapter = new ArrayAdapter<>(form.getContext(),
                android.R.layout.simple_spinner_dropdown_item, choices);
        field.setAdapter(adapter);
        field.setSelection(Arrays.asList(choices).indexOf(value));
        field.setContentDescription(title);
        form.addView(field);
        return field;
    }

    void show(Activity activity, String paired) {
        ScrollView scroll = new ScrollView(activity);
        LinearLayout form = new LinearLayout(activity);
        form.setOrientation(LinearLayout.VERTICAL);
        form.setPadding(48, 12, 48, 12);
        scroll.addView(form);
        int marker = paired.lastIndexOf('~');
        if (marker > paired.indexOf('#')) {
            TextView device = new TextView(activity);
            device.setText("Device ID · " + paired.substring(marker + 1));
            device.setTextIsSelectable(true);
            form.addView(device);
        }
        CheckBox waits = toggle(form, "Needs attention", attention);
        CheckBox turns = toggle(form, "Turn finished", finished);
        CheckBox details = toggle(form, "Live session counts", live);
        Spinner focus = seconds(form, "Delay while viewing (seconds)", delay);
        Spinner desk = seconds(form, "Quiet after computer input (seconds)", away);
        Spinner end = seconds(form, "Keep counts after work stops (seconds)", linger);
        new AlertDialog.Builder(activity).setTitle("Session alerts").setView(scroll)
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Save", (dialog, button) -> prefs.edit()
                        .putBoolean("attention", waits.isChecked()).putBoolean("finished", turns.isChecked())
                        .putBoolean("live", details.isChecked()).putInt("delay", (Integer) focus.getSelectedItem())
                        .putInt("away", (Integer) desk.getSelectedItem()).putInt("linger", (Integer) end.getSelectedItem())
                        .apply()).show();
    }
}
