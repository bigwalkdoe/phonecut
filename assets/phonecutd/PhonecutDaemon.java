package com.phonecut.daemon;

import android.app.UiAutomation;
import android.accessibilityservice.AccessibilityService;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Persistent on-device daemon for phonecut.
 *
 * Protocol: NDJSON over TCP (one request per line, one response per line).
 * Commands: ping, dump, tap, long_press, swipe, input_text, key, wait_idle
 *
 * Build (requires Android SDK):
 *   javac -classpath $ANDROID_JAR -d out PhonecutDaemon.java
 *   d8 --output out out/com/phonecut/daemon/*.class
 *   # produces classes.dex -> rename to phonecutd.dex
 * Run on device:
 *   CLASSPATH=/data/local/tmp/phonecutd.dex app_process /data/local/tmp com.phonecut.daemon.PhonecutDaemon
 */
public final class PhonecutDaemon {
    private static final int PORT = 9008;
    private static final AtomicLong LAST_UI_EVENT = new AtomicLong(System.currentTimeMillis());
    private static UiAutomation uiAutomation;
    private static boolean forceShell = false;
    private static String lastActionMode = null;
    private static long lastActionDurationMs = -1;
    private static String uiAutomationError = "not-initialized";
    private static final boolean DEBUG = "1".equals(System.getenv("PHONECUTD_DEBUG"));

    public static void main(String[] args) throws Exception {
        HandlerThread ht = new HandlerThread("pcd");
        ht.start();
        Handler handler = new Handler(ht.getLooper());
        try {
            Object connection = null;
            StringBuilder dbg = new StringBuilder();
            try {
                Class<?> amClass = Class.forName("android.app.ActivityManager");
                Object am = amClass.getMethod("getService").invoke(null);
                connection = am.getClass().getMethod("getUiAutomationConnection").invoke(am);
                dbg.append("conn=").append(connection != null).append(";");
            } catch (Throwable t) { dbg.append("connErr=").append(t).append(";"); }
            // Prefer constructor(Looper, UiAutomationConnection)
            if (connection != null) {
                try {
                    for (java.lang.reflect.Constructor<?> c : UiAutomation.class.getDeclaredConstructors()) {
                        Class<?>[] p = c.getParameterTypes();
                        if (p.length == 2 && p[0] == android.os.Looper.class) {
                            c.setAccessible(true);
                            uiAutomation = (UiAutomation) c.newInstance(ht.getLooper(), connection);
                            dbg.append("ctor2;");
                            break;
                        }
                    }
                } catch (Throwable t) { dbg.append("ctor2Err=").append(t).append(";"); }
            }
            if (uiAutomation == null) {
                try { uiAutomation = UiAutomation.class.getDeclaredConstructor().newInstance(); dbg.append("ctor0;"); } catch (Throwable t) { dbg.append("ctor0Err=").append(t.getClass().getSimpleName()).append(";"); }
            }
            if (uiAutomation == null) {
                try { uiAutomation = (UiAutomation) UiAutomation.class.getDeclaredConstructor(android.os.Looper.class).newInstance(ht.getLooper()); dbg.append("ctorL;"); } catch (Throwable t) { dbg.append("ctorLErr=").append(t.getClass().getSimpleName()).append(";"); }
            }
            boolean connected = (uiAutomation != null && connection != null && dbg.indexOf("ctor2;") >= 0);
            if (uiAutomation != null && !connected && connection != null) {
                try {
                    for (java.lang.reflect.Method m : UiAutomation.class.getMethods()) {
                        if (m.getName().equals("connect") && m.getParameterTypes().length == 1 && m.getParameterTypes()[0] != int.class) {
                            m.invoke(uiAutomation, connection); connected = true; dbg.append("connectConn;"); break;
                        }
                    }
                } catch (Throwable t) { dbg.append("connectConnErr=").append(t).append(";"); }
            }
            if (uiAutomation != null && !connected) {
                try { UiAutomation.class.getMethod("connect").invoke(uiAutomation); connected = true; dbg.append("connect0;"); } catch (Throwable t) { dbg.append("connect0Err=").append(t.getClass().getSimpleName()).append(";"); }
            }
            if (uiAutomation != null && !connected) {
                try { UiAutomation.class.getMethod("connect", int.class).invoke(uiAutomation, 0); connected = true; dbg.append("connect1;"); } catch (Throwable t) { dbg.append("connect1Err=").append(t.getClass().getSimpleName()).append(";"); }
            }
            if (uiAutomation != null) {
                try {
                    uiAutomation.setOnAccessibilityEventListener(new UiAutomation.OnAccessibilityEventListener() {
                        @Override
                        public void onAccessibilityEvent(AccessibilityEvent event) {
                            if (event == null) return;
                            int t = event.getEventType();
                            if (t == AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED
                                    || t == AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED
                                    || t == AccessibilityEvent.TYPE_WINDOWS_CHANGED
                                    || t == AccessibilityEvent.TYPE_VIEW_SCROLLED) {
                                LAST_UI_EVENT.set(System.currentTimeMillis());
                            }
                        }
                    });
                } catch (Throwable t) { dbg.append("listenerErr=").append(t.getClass().getSimpleName()).append(";"); }
                try {
                    AccessibilityNodeInfo root = uiAutomation.getRootInActiveWindow();
                    if (root == null) { uiAutomationError = dbg.toString() + "root-null"; }
                    else { root.recycle(); uiAutomationError = dbg.toString() + "ok"; }
                } catch (Throwable t) {
                    uiAutomationError = dbg.toString() + "rootErr=" + t;
                    uiAutomation = null;
                }
            } else {
                uiAutomationError = dbg.toString() + "no-uiAutomation";
            }
        } catch (Throwable t) {
            uiAutomation = null;
            uiAutomationError = String.valueOf(t);
        }

        ServerSocket server = new ServerSocket(PORT);
        while (true) {
            final Socket socket = server.accept();
            Thread t = new Thread(new Runnable() {
                @Override public void run() { handle(socket); }
            });
            t.setDaemon(true);
            t.start();
        }
    }

    private static void handle(Socket socket) {
        try {
            BufferedReader in = new BufferedReader(new InputStreamReader(socket.getInputStream(), "UTF-8"));
            BufferedWriter out = new BufferedWriter(new OutputStreamWriter(socket.getOutputStream(), "UTF-8"));
            String line;
            while ((line = in.readLine()) != null) {
                String resp;
                try {
                    resp = dispatch(line);
                } catch (Throwable t) {
                    resp = "{\"ok\":false,\"error\":" + json(t.toString()) + "}";
                }
                out.write(resp);
                out.write("\n");
                out.flush();
            }
        } catch (Throwable ignored) {
        } finally {
            try { socket.close(); } catch (Throwable ignored) {}
        }
    }

    private static String dispatch(String line) throws Exception {
        String cmd = getString(line, "cmd");
        if ("ping".equals(cmd)) {
            String base = "{\"ok\":true,\"message\":\"pong\",\"has_ui_automation\":" + (uiAutomation != null);
            if (DEBUG) base += ",\"ui_error\":" + json(uiAutomationError);
            return base + "}";
        }
        if ("dump".equals(cmd)) return dump();
        if ("tap".equals(cmd)) return tap(line, false);
        if ("long_press".equals(cmd)) return tap(line, true);
        if ("swipe".equals(cmd)) return swipe(line);
        if ("input_text".equals(cmd)) return inputText(line);
        if ("key".equals(cmd)) return key(line);
        if ("wait_idle".equals(cmd)) return waitIdle(line);
        if ("force_shell".equals(cmd)) { forceShell = getBool(line, "force_shell"); return "{\"ok\":true}"; }
        if ("status".equals(cmd)) return statusJson();
        return "{\"ok\":false,\"error\":\"unknown cmd\"}";
    }

    private static String dump() throws Exception {
        if (uiAutomation == null) return "{\"ok\":false,\"error\":\"uiautomation unavailable\"}";
        AccessibilityNodeInfo root = uiAutomation.getRootInActiveWindow();
        if (root == null) return "{\"ok\":false,\"error\":\"no active window\"}";
        StringBuilder xml = new StringBuilder(65536);
        xml.append("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy>");
        walk(root, xml);
        xml.append("</hierarchy>");
        return "{\"ok\":true,\"xml\":" + json(xml.toString()) + "}";
    }

    private static void walk(AccessibilityNodeInfo node, StringBuilder xml) {
        if (node == null) return;
        android.graphics.Rect r = new android.graphics.Rect();
        node.getBoundsInScreen(r);
        xml.append("<node ");
        attr(xml, "class", node.getClassName());
        attr(xml, "resource-id", node.getViewIdResourceName());
        attr(xml, "text", node.getText());
        attr(xml, "content-desc", node.getContentDescription());
        attr(xml, "package", node.getPackageName());
        xml.append("checkable=\"").append(node.isCheckable()).append("\" ");
        xml.append("checked=\"").append(node.isChecked()).append("\" ");
        xml.append("clickable=\"").append(node.isClickable()).append("\" ");
        xml.append("enabled=\"").append(node.isEnabled()).append("\" ");
        xml.append("focusable=\"").append(node.isFocusable()).append("\" ");
        xml.append("focused=\"").append(node.isFocused()).append("\" ");
        xml.append("scrollable=\"").append(node.isScrollable()).append("\" ");
        xml.append("long-clickable=\"").append(node.isLongClickable()).append("\" ");
        xml.append("password=\"").append(node.isPassword()).append("\" ");
        xml.append("selected=\"").append(node.isSelected()).append("\" ");
        xml.append("bounds=\"[").append(r.left).append(",").append(r.top).append("][")
           .append(r.right).append(",").append(r.bottom).append("]\" ");
        int count = node.getChildCount();
        if (count == 0) {
            xml.append("/>");
            return;
        }
        xml.append(">");
        for (int i = 0; i < count; i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child != null) {
                walk(child, xml);
                child.recycle();
            }
        }
        xml.append("</node>");
    }

    private static void attr(StringBuilder xml, String name, CharSequence value) {
        if (value == null) return;
        xml.append(name).append("=\"");
        xml.append(escapeXml(value.toString()));
        xml.append("\" ");
    }

    private static String tap(String line, boolean longPress) throws Exception {
        int x = getInt(line, "x", 0);
        int y = getInt(line, "y", 0);
        final long start = System.currentTimeMillis();
        if (uiAutomation != null) {
            final int fx = x, fy = y; final boolean fl = longPress;
            if (runInjectWithTimeout(new Runnable() {
                @Override public void run() {
                    try {
                        long down = System.currentTimeMillis();
                        long duration = fl ? 800 : 80;
                        injectTouch(android.view.MotionEvent.ACTION_DOWN, fx, fy, down, down);
                        Thread.sleep(duration);
                        injectTouch(android.view.MotionEvent.ACTION_UP, fx, fy, down, down + duration);
                    } catch (Throwable ignored) {}
                }
            }, 1200)) return okResult("ui_injection", start);
        }
        if (longPress) runCmd("input swipe " + x + " " + y + " " + x + " " + y + " 800");
        else runCmd("input tap " + x + " " + y);
        return okResult("shell_fallback", start);
    }

    private static String swipe(String line) throws Exception {
        int x1 = getInt(line, "x", 0), y1 = getInt(line, "y", 0);
        int x2 = getInt(line, "x2", 0), y2 = getInt(line, "y2", 0);
        long dur = getLong(line, "duration_ms", 200);
        final long start = System.currentTimeMillis();
        if (uiAutomation != null) {
            final int fx1=x1,fy1=y1,fx2=x2,fy2=y2; final long fdur=dur;
            if (runInjectWithTimeout(new Runnable() {
                @Override public void run() {
                    try {
                        long down = System.currentTimeMillis();
                        int steps = Math.max(10, (int) (fdur / 16));
                        injectTouch(android.view.MotionEvent.ACTION_DOWN, fx1, fy1, down, down);
                        for (int i = 1; i < steps; i++) {
                            float t = (float) i / (float) steps;
                            int mx = (int) (fx1 + (fx2 - fx1) * t);
                            int my = (int) (fy1 + (fy2 - fy1) * t);
                            injectTouch(android.view.MotionEvent.ACTION_MOVE, mx, my, down, down + (long) (fdur * t));
                            Thread.sleep(16);
                        }
                        injectTouch(android.view.MotionEvent.ACTION_UP, fx2, fy2, down, down + fdur);
                    } catch (Throwable ignored) {}
                }
            }, Math.max(1500, dur + 1000))) return okResult("ui_injection", start);
        }
        runCmd("input swipe " + x1 + " " + y1 + " " + x2 + " " + y2 + " " + dur);
        return okResult("shell_fallback", start);
    }

    private static String statusJson() {
        return "{\"ok\":true,\"last_action_mode\":\"" + (lastActionMode == null ? "none" : lastActionMode) + "\",\"last_action_duration_ms\":" + lastActionDurationMs + "}";
    }

    private static String okResult(String mode, long start) {
        return "{\"ok\":true,\"mode\":\"" + mode + "\",\"duration_ms\":" + (System.currentTimeMillis() - start) + "}";
    }

    private static boolean runInjectWithTimeout(final Runnable r, long timeoutMs) {
        final java.util.concurrent.atomic.AtomicBoolean done = new java.util.concurrent.atomic.AtomicBoolean(false);
        Thread t = new Thread(new Runnable() { @Override public void run() { try { r.run(); done.set(true); } catch (Throwable ignored) {} } }, "pc-inject");
        t.setDaemon(true); t.start();
        try { t.join(timeoutMs); } catch (InterruptedException ignored) {}
        return done.get();
    }

    private static void injectTouch(int action, int x, int y, long downTime, long eventTime) throws Exception {
        android.view.MotionEvent ev = android.view.MotionEvent.obtain(downTime, eventTime, action, x, y, 0);
        ev.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
        uiAutomation.injectInputEvent(ev, true);
        ev.recycle();
    }

    private static String inputText(String line) throws Exception {
        String text = getString(line, "text");
        boolean submit = getBool(line, "submit");
        if (text == null) text = "";
        // Use shell input; escape spaces/quotes minimally.
        String escaped = "'" + text.replace("'", "'\\''") + "'";
        runCmd("input text " + escaped);
        if (submit) runCmd("input keyevent 66");
        return "{\"ok\":true}";
    }

    private static String key(String line) throws Exception {
        int code = getInt(line, "keycode", 0);
        runCmd("input keyevent " + code);
        return "{\"ok\":true}";
    }

    private static void sendKey(int keycode) throws Exception {
        if (uiAutomation == null) throw new IllegalStateException("uiautomation unavailable");
        long now = System.currentTimeMillis();
        android.view.KeyEvent down = new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN, keycode, 0);
        android.view.KeyEvent up = new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_UP, keycode, 0);
        uiAutomation.injectInputEvent(down, true);
        uiAutomation.injectInputEvent(up, true);
    }

    private static String waitIdle(String line) throws Exception {
        long quietMs = getLong(line, "quiet_ms", 50);
        long timeoutMs = getLong(line, "timeout_ms", 3000);
        long start = System.currentTimeMillis();
        while (System.currentTimeMillis() - start < timeoutMs) {
            long last = LAST_UI_EVENT.get();
            long now = System.currentTimeMillis();
            if (now - last >= quietMs) {
                return "{\"ok\":true,\"idle\":true,\"elapsed_ms\":" + (now - start) + "}";
            }
            Thread.sleep(Math.min(25, quietMs));
        }
        return "{\"ok\":true,\"idle\":false,\"elapsed_ms\":" + (System.currentTimeMillis() - start) + "}";
    }

    // Minimal JSON helpers (no external deps on device).
    private static String getString(String json, String key) {
        String needle = "\"" + key + "\":";
        int i = json.indexOf(needle);
        if (i < 0) return null;
        i += needle.length();
        while (i < json.length() && Character.isWhitespace(json.charAt(i))) i++;
        if (i >= json.length()) return null;
        if (json.charAt(i) == '"') {
            i++;
            StringBuilder sb = new StringBuilder();
            while (i < json.length()) {
                char c = json.charAt(i++);
                if (c == '\\' && i < json.length()) { sb.append(json.charAt(i++)); continue; }
                if (c == '"') break;
                sb.append(c);
            }
            return sb.toString();
        }
        return null;
    }
    private static int getInt(String json, String key, int def) {
        Long v = getNum(json, key); return v == null ? def : v.intValue();
    }
    private static long getLong(String json, String key, long def) {
        Long v = getNum(json, key); return v == null ? def : v;
    }
    private static boolean getBool(String json, String key) {
        String needle = "\"" + key + "\":";
        int i = json.indexOf(needle); if (i < 0) return false;
        String rest = json.substring(i + needle.length()).trim();
        return rest.startsWith("true");
    }
    private static Long getNum(String json, String key) {
        String needle = "\"" + key + "\":";
        int i = json.indexOf(needle); if (i < 0) return null;
        i += needle.length();
        while (i < json.length() && Character.isWhitespace(json.charAt(i))) i++;
        int j = i;
        while (j < json.length() && (Character.isDigit(json.charAt(j)) || json.charAt(j) == '-')) j++;
        if (j == i) return null;
        try { return Long.parseLong(json.substring(i, j)); } catch (Exception e) { return null; }
    }
    private static String json(String s) {
        if (s == null) return "null";
        StringBuilder sb = new StringBuilder("\"");
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\' || c == '"') { sb.append('\\').append(c); }
            else if (c == '\n') sb.append("\\n");
            else if (c == '\r') sb.append("\\r");
            else if (c == '\t') sb.append("\\t");
            else if (c < 32) sb.append(' ');
            else sb.append(c);
        }
        sb.append("\"");
        return sb.toString();
    }
    private static String escapeXml(String s) {
        return s.replace("&","&amp;").replace("<","&lt;").replace(">","&gt;").replace("\"","&quot;").replace("'","&apos;");
    }


    private static void runCmd(String cmd) throws Exception {
        Process p = new ProcessBuilder("sh", "-c", cmd).start();
        p.waitFor();
    }
}

