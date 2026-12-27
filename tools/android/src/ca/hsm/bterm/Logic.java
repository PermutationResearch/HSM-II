package ca.hsm.bterm;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** What the app decides, apart from anything of Android, so that it can be tested. */
public final class Logic {
    private Logic() {}

    /** The address `bterm ctl share` prints: the machine, then the key after `#`. */
    private static final Pattern ADDRESS = Pattern.compile("(https?://[^\\s/#?]+)/?#((?:pair-)?[0-9a-f]{64})(?![0-9a-zA-Z~])");

    /** The address in a text that was pasted or shared, or null. */
    public static String address(String text) {
        if (text == null) return null;
        Matcher found = ADDRESS.matcher(text);
        return found.find() ? found.group(1) + "/#" + found.group(2) : null;
    }

    public static boolean invitation(String address) {
        return address != null && address.contains("/#pair-");
    }

    /** The origin comes from the invitation, never from a server response. */
    public static String issued(String address, String credential) {
        if (!invitation(address) || !credential.matches("[0-9a-f]{64}~[0-9a-f]{16}")) {
            throw new IllegalArgumentException("Invalid device link");
        }
        return address.substring(0, address.indexOf('#') + 1) + credential;
    }

    /** Whether a page at `url` is the paired machine's: only it may reach the app. */
    public static boolean ofMachine(String url, String paired) {
        if (url == null || paired == null) return false;
        String origin = paired.substring(0, paired.indexOf("/#") + 1);
        return url.startsWith(origin);
    }

    /** Retain unanswered prompts until they clear or their grace period expires. */
    public static final class Alerts {
        private final Map<String, String> revisions = new HashMap<>();
        private final Map<String, Long> waitingSince = new HashMap<>();

        public boolean due(String name, String state, String prompt, long now, boolean near,
                           boolean focused, int delay, boolean attention, boolean finished) {
            String version = state + ":" + prompt;
            String old = revisions.put(name, version);
            if (!version.equals(old)) {
                waitingSince.remove(name);
                if ("blocked".equals(state)) waitingSince.put(name, now);
                else return old != null && finished && !near && !focused
                        && ("done".equals(state) || "error".equals(state));
            }
            Long since = waitingSince.get(name);
            if (since == null || !attention || near || (focused && now - since < delay)) return false;
            waitingSince.remove(name);
            return true;
        }

        public void retain(java.util.Set<String> active) {
            revisions.keySet().retainAll(active);
            waitingSince.keySet().retainAll(active);
        }
    }

    private static String said(String state) {
        switch (state) {
            case "blocked": return "needs you";
            case "error": return "stopped";
            case "done": return "is done";
            default: return null;
        }
    }

    /**
     * What to notify of, given one `name TAB state` line per session and what each
     * was last seen to be, which this brings up to date. The first look tells
     * only of what waits for an answer, so opening the app is not a flood.
     */
    public static List<String> news(Map<String, String> seen, String sessions) {
        boolean first = seen.isEmpty();
        List<String> out = new ArrayList<>();
        Map<String, String> now = new HashMap<>();
        for (String line : sessions.split("\n")) {
            int tab = line.indexOf('\t');
            if (tab <= 0) continue;
            String name = line.substring(0, tab);
            String state = line.substring(tab + 1);
            now.put(name, state);
            String what = said(state);
            if (what == null || state.equals(seen.get(name))) continue;
            if (first && !state.equals("blocked")) continue;
            out.add(name + " " + what);
        }
        seen.clear();
        seen.putAll(now);
        return out;
    }

    /** Text shared into the app, as it is typed at the prompt: one line, never run. */
    public static String typed(String shared) {
        return shared == null ? "" : shared.replaceAll("[\\x00-\\x1f\\x7f]+", " ").trim();
    }
}
