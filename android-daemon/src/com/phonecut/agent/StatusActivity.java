package com.phonecut.agent;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Button;
import android.widget.TextView;
import android.widget.Toast;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;

public class StatusActivity extends Activity {
    private static final String ADB_START = "adb shell am instrument -w -e port 9008 com.phonecut.agent/.AgentInstrumentation";
    private static final String DOCS_URL = "https://github.com/bigwalkdoe/phonecut";
    private static final int TARGET_VERSION_CODE = 12;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable poll = new Runnable() {
        @Override public void run() {
            refresh(false);
            handler.postDelayed(this, 5000);
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_status);

        ((TextView) findViewById(R.id.version)).setText(versionLine());

        ((Button) findViewById(R.id.btn_refresh)).setOnClickListener(v -> refresh(true));
        ((Button) findViewById(R.id.btn_copy)).setOnClickListener(v -> copyStartCommand());
        ((Button) findViewById(R.id.btn_update)).setOnClickListener(v -> copyUpdateCommand());
        ((Button) findViewById(R.id.btn_docs)).setOnClickListener(v -> openDocs());

        refresh(true);
    }

    @Override
    protected void onResume() {
        super.onResume();
        handler.removeCallbacks(poll);
        handler.post(poll);
    }

    @Override
    protected void onPause() {
        super.onPause();
        handler.removeCallbacks(poll);
    }

    private String versionLine() {
        try {
            PackageInfo p = getPackageManager().getPackageInfo(getPackageName(), 0);
            long vc = (android.os.Build.VERSION.SDK_INT >= 28) ? p.getLongVersionCode() : p.versionCode;
            return "Version: " + p.versionName + " (" + vc + ")  package: " + getPackageName();
        } catch (Throwable t) {
            return "Version: unknown (" + t + ")";
        }
    }

    private void refresh(boolean manual) {
        final TextView status = (TextView) findViewById(R.id.status);
        final TextView details = (TextView) findViewById(R.id.details);
        if (manual) status.setText("Status: checking local daemon (127.0.0.1:9008)...");
        new Thread(new Runnable() {
            @Override public void run() {
                final String result = probe();
                handler.post(new Runnable() {
                    @Override public void run() {
                        if (result.startsWith("OK|")) {
                            String payload = result.substring(3);
                            boolean hasUi = payload.contains("\"has_ui_automation\":true");
                            String mode = hasUi ? "UiAutomation available (fast dump path)" : "reachable (fallback/limited mode)";
                            boolean needsUpdate = TARGET_VERSION_CODE > installedVersionCode();
                            status.setText("Status: daemon reachable — " + mode + (needsUpdate ? "  [update available]" : ""));
                            details.setText(payload
                                    + "\n\nInstalled versionCode: " + installedVersionCode()
                                    + " (target " + TARGET_VERSION_CODE + ")"
                                    + "\nMode: " + (hasUi ? "instrumentation/ui-automation" : "degraded/fallback")
                                    + "\nNeeds update: " + needsUpdate
                                    + "\n" + lastActionInfo()
                                    + "\nPolling: every 5s");
                        } else {
                            status.setText("Status: daemon not reachable");
                            details.setText(result
                                    + "\n\nInstalled versionCode: " + installedVersionCode()
                                    + " (target " + TARGET_VERSION_CODE + ")"
                                    + "\nNeeds update: " + (TARGET_VERSION_CODE > installedVersionCode())
                                    + "\nThe agent runs as an instrumentation daemon. Start it from phonecut/adb.");
                        }
                    }
                });
            }
        }).start();
    }

    private String lastActionInfo() {
        try {
            final String[] out = new String[1];
            new Thread(new Runnable() {
                @Override public void run() {
                    try {
                        java.net.Socket s = new java.net.Socket();
                        s.connect(new java.net.InetSocketAddress("127.0.0.1", 9008), 800);
                        OutputStreamWriter w = new OutputStreamWriter(s.getOutputStream(), "UTF-8");
                        w.write("{\"cmd\":\"status\"}\n");
                        w.flush();
                        BufferedReader in = new BufferedReader(new InputStreamReader(s.getInputStream(), "UTF-8"));
                        s.setSoTimeout(800);
                        String line = in.readLine();
                        if (line == null) out[0] = "last action: unknown";
                        else {
                            org.json.JSONObject o = new org.json.JSONObject(line);
                            String mode = o.optString("last_action_mode", "none");
                            long dur = o.optLong("last_action_duration_ms", -1);
                            out[0] = "last action: " + mode + " (" + (dur < 0 ? "?" : dur + "ms") + ")";
                        }
                        s.close();
                    } catch (Throwable t) {
                        out[0] = "last action: unknown (" + t + ")";
                    }
                }
            }).start();
            // Simple sync wait (UI thread) to avoid threading complexity in this minimal screen.
            long t0 = System.currentTimeMillis();
            while (out[0] == null && System.currentTimeMillis() - t0 < 800) { Thread.sleep(10); }
            return out[0] == null ? "last action: unknown" : out[0];
        } catch (Throwable t) {
            return "last action: unknown (" + t + ")";
        }
    }

    private int installedVersionCode() {
        try {
            PackageInfo p = getPackageManager().getPackageInfo(getPackageName(), 0);
            return (android.os.Build.VERSION.SDK_INT >= 28) ? (int) p.getLongVersionCode() : p.versionCode;
        } catch (Throwable t) {
            return 0;
        }
    }
    private void copyUpdateCommand() {
        String cmd = "phonecut install";
        try {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            cm.setPrimaryClip(ClipData.newPlainText("update phonecut agent", cmd));
            Toast.makeText(this, "Copied update command", Toast.LENGTH_SHORT).show();
        } catch (Throwable t) {
            Toast.makeText(this, "Copy failed: " + t, Toast.LENGTH_SHORT).show();
        }
    }

    private void copyStartCommand() {
        try {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            cm.setPrimaryClip(ClipData.newPlainText("adb start phonecut agent", ADB_START));
            Toast.makeText(this, "Copied adb start command", Toast.LENGTH_SHORT).show();
        } catch (Throwable t) {
            Toast.makeText(this, "Copy failed: " + t, Toast.LENGTH_SHORT).show();
        }
    }

    private void openDocs() {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(DOCS_URL)));
        } catch (Throwable t) {
            Toast.makeText(this, "Could not open docs: " + t, Toast.LENGTH_SHORT).show();
        }
    }

    private String probe() {
        Socket s = null;
        try {
            s = new Socket();
            s.connect(new InetSocketAddress("127.0.0.1", 9008), 800);
            OutputStreamWriter out = new OutputStreamWriter(s.getOutputStream(), "UTF-8");
            out.write("{\"cmd\":\"ping\"}\n");
            out.flush();
            BufferedReader in = new BufferedReader(new InputStreamReader(s.getInputStream(), "UTF-8"));
            s.setSoTimeout(1000);
            String line = in.readLine();
            if (line == null) return "No response";
            return "OK|" + line;
        } catch (Throwable t) {
            return String.valueOf(t);
        } finally {
            try { if (s != null) s.close(); } catch (Throwable ignored) {}
        }
    }
}
