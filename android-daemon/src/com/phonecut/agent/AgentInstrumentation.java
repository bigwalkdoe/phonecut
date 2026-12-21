package com.phonecut.agent;

import android.app.Instrumentation;
import android.app.UiAutomation;
import android.os.Bundle;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.text.SimpleDateFormat;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Date;
import java.util.Iterator;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicLong;

public final class AgentInstrumentation extends Instrumentation {
    private static final int PORT = 9008;
    private static final AtomicLong LAST_UI_EVENT = new AtomicLong(System.currentTimeMillis());
    private volatile UiAutomation uiAutomation;
    private volatile boolean forceShell = false;
    private volatile String lastActionMode = null;
    private volatile long lastActionDurationMs = -1;
    private static final int HISTORY_LIMIT = 10;
    private static final ArrayDeque<HistoryEntry> HISTORY = new ArrayDeque<>();
    private static final Object HISTORY_LOCK = new Object();
    private volatile ServerSocket serverSocket;

    private static final class HistoryEntry {
        final String timestamp;
        final String method;
        final long durationMs;
        final boolean ok;

        HistoryEntry(String timestamp, String method, long durationMs, boolean ok) {
            this.timestamp = timestamp;
            this.method = method;
            this.durationMs = durationMs;
            this.ok = ok;
        }
    }

    @Override
    public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override
    public void onStart() {
        super.onStart();
        try {
            uiAutomation = null;
            try {
                uiAutomation = getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
            } catch (Throwable t) {
                try { uiAutomation = getUiAutomation(); } catch (Throwable ignored) {}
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
                } catch (Throwable ignored) {}
            }

            serverSocket = new ServerSocket(PORT, 16, InetAddress.getByName("127.0.0.1"));
            Thread acceptThread = new Thread(new Runnable() {
                @Override public void run() { acceptLoop(); }
            }, "phonecut-agent-accept");
            acceptThread.setDaemon(true);
            acceptThread.start();

            // Keep instrumentation alive (am instrument -w).
            while (!Thread.currentThread().isInterrupted()) {
                try { Thread.sleep(60_000); } catch (InterruptedException e) { break; }
            }
        } catch (Throwable t) {
            // Report failure and finish so am instrument doesn't hang forever.
            Bundle b = new Bundle();
            b.putString("error", String.valueOf(t));
            finish(1, b);
        }
    }

    private void acceptLoop() {
        try {
            while (serverSocket != null && !serverSocket.isClosed()) {
                final Socket socket = serverSocket.accept();
                Thread t = new Thread(new Runnable() {
                    @Override public void run() { handle(socket); }
                }, "phonecut-agent-client");
                t.setDaemon(true);
                t.start();
            }
        } catch (Throwable ignored) {}
    }

    private void handle(Socket socket) {
        try {
            BufferedReader in = new BufferedReader(new InputStreamReader(socket.getInputStream(), "UTF-8"));
            BufferedWriter out = new BufferedWriter(new OutputStreamWriter(socket.getOutputStream(), "UTF-8"));
            String line;
            while ((line = in.readLine()) != null) {
                String resp;
                try {
                    resp = dispatch(line);
                } catch (Throwable t) {
                    resp = "{\"ok\":false,\"error\":" + json(String.valueOf(t)) + "}";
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

    private String dispatch(String line) throws Exception {
        String cmd = getString(line, "cmd");
        long start = System.currentTimeMillis();
        String resp;
        try {
            resp = dispatchInternal(line);
        } catch (Throwable t) {
            resp = "{\"ok\":false,\"error\":" + json(String.valueOf(t)) + "}";
        }
        if (isTrackedCommand(cmd)) {
            recordHistory(cmd == null ? "unknown" : cmd, start, resp.startsWith("{\"ok\":true"));
        }
        return resp;
    }

    private static boolean isTrackedCommand(String cmd) {
        if (cmd == null) return false;
        return cmd.equals("dump") || cmd.equals("tap") || cmd.equals("long_press")
                || cmd.equals("swipe") || cmd.equals("input_text") || cmd.equals("key")
                || cmd.equals("wait_idle");
    }

    private String dispatchInternal(String line) throws Exception {
        String cmd = getString(line, "cmd");
        if ("ping".equals(cmd)) return pingJson();
        if ("dump".equals(cmd)) return dump();
        if ("tap".equals(cmd)) return tap(line, false);
        if ("long_press".equals(cmd)) return tap(line, true);
        if ("swipe".equals(cmd)) return swipe(line);
        if ("input_text".equals(cmd)) return inputText(line);
        if ("key".equals(cmd)) return key(line);
        if ("wait_idle".equals(cmd)) return waitIdle(line);
        if ("force_shell".equals(cmd)) { forceShell = getBool(line, "force_shell"); return "{\"ok\":true}"; }
        if ("status".equals(cmd)) return statusJson();
        if ("stats".equals(cmd)) return statsJson();
        return "{\"ok\":false,\"error\":\"unknown cmd\"}";
    }

    private String pingJson() {
        return "{\"ok\":true,\"message\":\"pong\",\"has_ui_automation\":" + (uiAutomation != null)
                + ",\"last_action_mode\":\"" + (lastActionMode == null ? "none" : lastActionMode) + "\""
                + ",\"last_action_duration_ms\":" + lastActionDurationMs
                + ",\"history\":" + historyJson() + "}";
    }

    private String statsJson() {
        return "{\"ok\":true,\"has_ui_automation\":" + (uiAutomation != null)
                + ",\"last_action_mode\":\"" + (lastActionMode == null ? "none" : lastActionMode) + "\""
                + ",\"last_action_duration_ms\":" + lastActionDurationMs
                + ",\"history\":" + historyJson() + "}";
    }

    private static void recordHistory(String method, long start, boolean ok) {
        long duration = System.currentTimeMillis() - start;
        String timestamp = new SimpleDateFormat("HH:mm:ss", Locale.US).format(new Date(start));
        HistoryEntry entry = new HistoryEntry(timestamp, method, duration, ok);
        synchronized (HISTORY_LOCK) {
            HISTORY.addLast(entry);
            while (HISTORY.size() > HISTORY_LIMIT) HISTORY.removeFirst();
        }
    }

    private String historyJson() {
        List<HistoryEntry> entries = new ArrayList<>();
        synchronized (HISTORY_LOCK) {
            for (Iterator<HistoryEntry> it = HISTORY.descendingIterator(); it.hasNext(); ) {
                entries.add(it.next());
            }
        }
        StringBuilder sb = new StringBuilder("[");
        for (int i = 0; i < entries.size(); i++) {
            if (i > 0) sb.append(',');
            HistoryEntry e = entries.get(i);
            sb.append("{\"ts\":\"").append(e.timestamp)
              .append("\",\"method\":\"").append(json(e.method))
              .append("\",\"duration_ms\":").append(e.durationMs)
              .append(",\"ok\":").append(e.ok).append("}");
        }
        return sb.append(']').toString();
    }

    private String dump() throws Exception {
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

    private String tap(String line, boolean longPress) throws Exception {
        int x = getInt(line, "x", 0);
        int y = getInt(line, "y", 0);
        final long start = System.currentTimeMillis();
        String mode;
        if (uiAutomation != null && !forceShell) {
            final int fx = x, fy = y;
            final boolean fl = longPress;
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
            }, 1200)) {
                return okResult("ui_injection", start);
            } else {
                mode = "shell_fallback";
            }
        } else {
            mode = "shell_fallback";
        }
        if (longPress) runCmd("input swipe " + x + " " + y + " " + x + " " + y + " 800");
        else runCmd("input tap " + x + " " + y);
        return okResult(mode, start);
    }

    private String swipe(String line) throws Exception {
        int x1 = getInt(line, "x", 0), y1 = getInt(line, "y", 0);
        int x2 = getInt(line, "x2", 0), y2 = getInt(line, "y2", 0);
        long dur = getLong(line, "duration_ms", 200);
        final long start = System.currentTimeMillis();
        String mode;
        if (uiAutomation != null && !forceShell) {
            final int fx1=x1,fy1=y1,fx2=x2,fy2=y2; final long fdur=dur;
            if (runInjectWithTimeout(new Runnable() {
                @Override public void run() {
                    try {
                        long down = System.currentTimeMillis();
                        int steps = Math.max(10, (int) (fdur / 16));
                        injectTouch(android.view.MotionEvent.ACTION_DOWN, fx1, fy1, down, down);
                        for (int i = 1; i < steps; i++) {
                            float t = (float) i / (float) steps;
                            int x = (int) (fx1 + (fx2 - fx1) * t);
                            int y = (int) (fy1 + (fy2 - fy1) * t);
                            injectTouch(android.view.MotionEvent.ACTION_MOVE, x, y, down, down + (long) (fdur * t));
                            Thread.sleep(16);
                        }
                        injectTouch(android.view.MotionEvent.ACTION_UP, fx2, fy2, down, down + fdur);
                    } catch (Throwable ignored) {}
                }
            }, Math.max(1500, dur + 1000))) {
                return okResult("ui_injection", start);
            } else {
                mode = "shell_fallback";
            }
        } else {
            mode = "shell_fallback";
        }
        runCmd("input swipe " + x1 + " " + y1 + " " + x2 + " " + y2 + " " + dur);
        return okResult(mode, start);
    }

    private String statusJson() {
        return "{\"ok\":true,\"last_action_mode\":\"" + (lastActionMode == null ? "none" : lastActionMode) + "\",\"last_action_duration_ms\":" + lastActionDurationMs + "}";
    }

    private String okResult(String mode, long start) {
        long dur = System.currentTimeMillis() - start;
        lastActionMode = mode;
        lastActionDurationMs = dur;
        return "{\"ok\":true,\"mode\":\"" + mode + "\",\"duration_ms\":" + dur + "}";
    }

    private boolean runInjectWithTimeout(final Runnable r, long timeoutMs) {
        final java.util.concurrent.atomic.AtomicBoolean done = new java.util.concurrent.atomic.AtomicBoolean(false);
        Thread t = new Thread(new Runnable() {
            @Override public void run() {
                try { r.run(); done.set(true); } catch (Throwable ignored) {}
            }
        }, "pc-inject");
        t.setDaemon(true);
        t.start();
        try { t.join(timeoutMs); } catch (InterruptedException ignored) {}
        return done.get();
    }

    private void injectTouch(int action, int x, int y, long downTime, long eventTime) throws Exception {
        android.view.MotionEvent ev = android.view.MotionEvent.obtain(downTime, eventTime, action, x, y, 0);
        ev.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
        uiAutomation.injectInputEvent(ev, true);
        ev.recycle();
    }

    private String inputText(String line) throws Exception {
        String text = getString(line, "text");
        boolean submit = getBool(line, "submit");
        if (text == null) text = "";
        // Use shell input; escape spaces/quotes minimally.
        String escaped = "'" + text.replace("'", "'\\''") + "'";
        runCmd("input text " + escaped);
        if (submit) runCmd("input keyevent 66");
        return "{\"ok\":true}";
    }

    private String key(String line) throws Exception {
        int code = getInt(line, "keycode", 0);
        runCmd("input keyevent " + code);
        return "{\"ok\":true}";
    }

    private void sendKey(int keycode) throws Exception {
        long now = System.currentTimeMillis();
        android.view.KeyEvent down = new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN, keycode, 0);
        android.view.KeyEvent up = new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_UP, keycode, 0);
        uiAutomation.injectInputEvent(down, true);
        uiAutomation.injectInputEvent(up, true);
    }

    private String waitIdle(String line) throws Exception {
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

    private static String getString(String json, String key) {
        String needle = "\"" + key + "\":";
        int i = json.indexOf(needle);
        if (i < 0) return null;
        i += needle.length();
        while (i < json.length() && Character.isWhitespace(json.charAt(i))) i++;
        if (i >= json.length() || json.charAt(i) != '"') return null;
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
    private static int getInt(String json, String key, int def) { Long v = getNum(json, key); return v == null ? def : v.intValue(); }
    private static long getLong(String json, String key, long def) { Long v = getNum(json, key); return v == null ? def : v; }
    private static boolean getBool(String json, String key) {
        String needle = "\"" + key + "\":";
        int i = json.indexOf(needle); if (i < 0) return false;
        return json.substring(i + needle.length()).trim().startsWith("true");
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

    private void runCmd(String cmd) throws Exception {
        Process p = new ProcessBuilder("sh", "-c", cmd).start();
        p.waitFor();
    }
}
