import ca.hsm.bterm.Logic;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

public final class LogicTest {
    private static int checked = 0;

    private static void is(Object got, Object want) {
        checked++;
        if (got == null ? want != null : !got.equals(want)) throw new AssertionError("got " + got + ", want " + want);
    }

    public static void main(String[] args) throws Exception {
        String key = "ab".repeat(32);
        String address = "http://10.0.0.5:8477/#" + key;
        is(Logic.address(address), address);
        is(Logic.address("Open this: http://10.0.0.5:8477#" + key + " now"), address);
        is(Logic.address("http://10.0.0.5:8477/#" + key.substring(1)), null);
        is(Logic.address("http://10.0.0.5:8477/#" + key + "a"), null);
        is(Logic.address("file:///x#" + key), null);
        is(Logic.address(null), null);
        String invite = "http://10.0.0.5:8477/#pair-" + key;
        is(Logic.address(invite), invite);
        is(Logic.invitation(invite), true);
        is(Logic.invitation(address), false);
        is(Logic.address(address + "~notvalid"), null);
        is(Logic.issued(invite, key + "~0123456789abcdef"), address + "~0123456789abcdef");
        try {
            Logic.issued(invite, key + "~../another");
            throw new AssertionError("accepted invalid device");
        } catch (IllegalArgumentException expected) { checked++; }

        String routes = invite + ",192.168.1.14,172.20.0.2";
        is(Logic.address(routes), routes);
        is(Logic.destinations(routes), "http://10.0.0.5:8477\nhttp://192.168.1.14:8477\nhttp://172.20.0.2:8477");
        String issued = Logic.redeem(routes, route -> {
            if (!route.startsWith("http://172.20.0.2:8477/")) throw new java.io.IOException();
            return key + "~0123456789abcdef";
        });
        is(issued, "http://172.20.0.2:8477/#" + key + "~0123456789abcdef");
        is(Logic.address(invite + ",203.0.113.12"), null);
        is(Logic.address(invite + ",192.168.1.256"), null);
        is(Logic.address(invite + ",192.168.1.1:9999"), null);
        is(Logic.address(invite + ",10.0.0.1/other"), null);
        is(Logic.address(invite + ",10.0.0.1.evil"), null);
        is(Logic.address("http://user@host/#" + key), null);
        is(Logic.address(address + ",127.0.0.1"), null);
        Logic.Live live = new Logic.Live();
        is(live.show(0, true, true, false, true, 180), false);
        is(live.show(1, true, true, false, false, 180), true);
        is(live.show(5, true, true, false, true, 180), true);
        is(live.show(184, false, true, false, false, 180), true);
        is(live.show(185, false, true, false, false, 180), false);
        is(live.show(190, true, true, true, false, 180), false);
        is(live.show(191, true, false, false, false, 180), false);

        is(Logic.ofMachine("http://10.0.0.5:8477/#x", address), true);
        is(Logic.ofMachine("http://10.0.0.5:84770/", address), false);
        is(Logic.ofMachine("http://evil.example/?http://10.0.0.5:8477/", address), false);

        Map<String, String> seen = new HashMap<>();
        is(Logic.news(seen, "a\tdone\nb\tblocked\nc\t"), List.of("b needs you"));
        is(Logic.news(seen, "a\tdone\nb\tblocked\nc\tworking"), List.of());
        is(Logic.news(seen, "a\tworking\nb\tblocked\nc\terror"), List.of("c stopped"));
        is(Logic.news(seen, "a\tdone\nb\tworking\nc\terror"), List.of("a is done"));
        is(Logic.news(seen, "a\tdone\nb\tblocked\nc\terror"), List.of("b needs you"));

        Logic.Alerts alerts = new Logic.Alerts();
        is(alerts.due("a", "blocked", "1", 0, false, true, 30, true, false), false);
        is(alerts.due("a", "blocked", "1", 29, false, true, 30, true, false), false);
        is(alerts.due("a", "blocked", "1", 30, false, true, 30, true, false), true);
        is(alerts.due("a", "blocked", "1", 31, false, false, 30, true, false), false);
        is(alerts.due("a", "blocked", "2", 32, true, false, 30, true, false), false);
        is(alerts.due("a", "blocked", "2", 80, false, false, 30, true, false), true);
        is(alerts.due("a", "done", "", 90, false, false, 30, true, false), false);
        is(alerts.due("a", "blocked", "3", 91, false, false, 30, false, true), false);
        is(alerts.due("a", "done", "", 92, false, false, 30, false, true), true);
        alerts.retain(java.util.Set.of());
        is(alerts.due("a", "done", "", 100, false, false, 30, false, true), false);

        is(Logic.typed("rm -rf x\nyes\r\u001b[A"), "rm -rf x yes [A");
        is(Logic.typed(null), "");
        System.out.println("ok " + checked + " checks");
    }
}
