package com.phonecut.agent;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;

public class StatusActivity extends Activity {
    private static final String ADB_START = "adb shell am instrument -w -e port 9008 com.phonecut.agent/.AgentInstrumentation";
    private static final String DOCS_URL = "https://github.com/bigwalkdoe/phonecut";
    private static final int TARGET_VERSION_CODE = 12;
    private static final int PORT = 9008;
    private static final int POLL_INTERVAL_MS = 5000;

    private static final int C_BG = 0xFF0B1220;
    private static final int C_CARD = 0xFF121722;
    private static final int C_STROKE = 0xFF263147;
    private static final int C_TEXT = 0xFFE6EDF3;
    private static final int C_MUTED = 0xFF93A1B5;
    private static final int C_ACCENT = 0xFF38BDF8;
    private static final int C_OK_BG = 0xFF143326;
    private static final int C_OK_TEXT = 0xFF34D399;
    private static final int C_WARN_BG = 0xFF332814;
    private static final int C_WARN_TEXT = 0xFFFBBF24;
    private static final int C_ERROR_BG = 0xFF33161A;
    private static final int C_ERROR_TEXT = 0xFFF87171;
    private static final int C_BTN_SECONDARY = 0xFF182030;
    private static final int C_ROW_TEXT = 0xFFC7D0DC;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final AtomicBoolean refreshing = new AtomicBoolean(false);
    private final Runnable poll = new Runnable() {
        @Override public void run() {
            refresh();
            handler.postDelayed(this, POLL_INTERVAL_MS);
        }
    };

    private TextView pill;
    private TextView modeValue;
    private TextView lastActionValue;
    private TextView pollValue;
    private TextView oemBanner;
    private TextView errorText;
    private LinearLayout historyContainer;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        setTheme(android.R.style.Theme_DeviceDefault_NoActionBar);
        super.onCreate(savedInstanceState);
        getWindow().setStatusBarColor(C_BG);
        getWindow().getDecorView().setBackgroundColor(C_BG);
        setContentView(buildUi());
        refresh();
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

    @Override
    protected void onDestroy() {
        handler.removeCallbacks(poll);
        super.onDestroy();
    }

    private LinearLayout buildUi() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(C_BG);
        int pad = dp(16);
        root.setPadding(pad, pad, pad, dp(20));

        TextView title = text("Phonecut Agent", 24, C_TEXT, false);
        title.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        root.addView(title);

        TextView subtitle = text(subtitleLine(), 11, C_MUTED, true);
        LinearLayout.LayoutParams subtitleLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subtitleLp.topMargin = dp(2);
        root.addView(subtitle, subtitleLp);

        LinearLayout health = card(C_CARD, C_STROKE, 1, 12, 16);
        pill = pill("● CHECKING · Starting", C_WARN_BG, C_WARN_TEXT);
        health.addView(pill);

        final Metric modeMetric = new Metric("Mode", "instrumentation");
        final Metric lastActionMetric = new Metric("Last Action", "—");
        final Metric pollMetric = new Metric("Poll", "5s · Auto");

        LinearLayout metrics = new LinearLayout(this);
        metrics.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams metricsLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        metricsLp.topMargin = dp(12);
        health.addView(metrics, metricsLp);

        addMetricRow(metrics, new Metric("Port", "127.0.0.1:9008"), modeMetric);
        addMetricRow(metrics, lastActionMetric, pollMetric);

        oemBanner = text("Tip: Enable 'Disable Permission Monitoring' in Developer Options if injection/UiAutomation is blocked.",
                11, C_WARN_TEXT, false);
        oemBanner.setBackground(rounded(C_WARN_BG, 8));
        oemBanner.setPadding(dp(10), dp(6), dp(10), dp(6));
        oemBanner.setVisibility(View.GONE);
        LinearLayout.LayoutParams oemLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        oemLp.topMargin = dp(8);
        health.addView(oemBanner, oemLp);

        errorText = text("", 11, C_ERROR_TEXT, false);
        errorText.setVisibility(View.GONE);
        LinearLayout.LayoutParams errorLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        errorLp.topMargin = dp(8);
        health.addView(errorText, errorLp);

        LinearLayout.LayoutParams healthLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        healthLp.topMargin = dp(16);
        root.addView(health, healthLp);

        LinearLayout historyCard = card(C_CARD, C_STROKE, 1, 12, 16);
        LinearLayout historyHeader = new LinearLayout(this);
        historyHeader.setOrientation(LinearLayout.HORIZONTAL);
        TextView historyTitle = text("Recent Actions", 14, C_TEXT, false);
        historyTitle.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        TextView historySub = text("last 10", 10, C_MUTED, true);
        historyHeader.addView(historyTitle, new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        historyHeader.addView(historySub);
        historyCard.addView(historyHeader);

        historyContainer = new LinearLayout(this);
        historyContainer.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams historyLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        historyLp.topMargin = dp(6);
        historyCard.addView(historyContainer, historyLp);
        root.addView(historyCard, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        Button refreshButton = styledButton("Refresh Status", C_ACCENT, 0xFF0B1220, 0, 14);
        refreshButton.setOnClickListener(v -> refresh());
        LinearLayout.LayoutParams refreshLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        refreshLp.topMargin = dp(16);
        root.addView(refreshButton, refreshLp);

        LinearLayout secondaryRow = new LinearLayout(this);
        secondaryRow.setOrientation(LinearLayout.HORIZONTAL);
        Button copyStart = styledButton("Copy Start Cmd", C_BTN_SECONDARY, C_TEXT, 1, 12);
        Button copyDiag = styledButton("Copy Diag JSON", C_BTN_SECONDARY, C_TEXT, 1, 12);
        LinearLayout.LayoutParams startLp = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        startLp.setMargins(0, 0, dp(8), 0);
        copyStart.setLayoutParams(startLp);
        copyDiag.setLayoutParams(new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        copyStart.setOnClickListener(v -> copyStartCommand());
        copyDiag.setOnClickListener(v -> copyDiagnostics());
        secondaryRow.addView(copyStart);
        secondaryRow.addView(copyDiag);
        LinearLayout.LayoutParams secondaryLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        secondaryLp.topMargin = dp(8);
        root.addView(secondaryRow, secondaryLp);

        LinearLayout commandCard = card(0xFF0B1220, C_STROKE, 1, 10, 12);
        commandCard.addView(text("Start command", 10, C_MUTED, false));
        LinearLayout commandRow = new LinearLayout(this);
        commandRow.setOrientation(LinearLayout.HORIZONTAL);
        TextView command = text(ADB_START, 10, C_TEXT, true);
        command.setMinLines(2);
        command.setMaxLines(2);
        commandRow.addView(command, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        TextView copy = link("Copy");
        copy.setOnClickListener(v -> copyStartCommand());
        TextView docs = link("Docs");
        docs.setOnClickListener(v -> openDocs());
        LinearLayout.LayoutParams copyLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        copyLp.setMargins(dp(8), 0, 0, 0);
        commandRow.addView(copy, copyLp);
        LinearLayout.LayoutParams docsLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        docsLp.setMargins(dp(4), 0, 0, 0);
        commandRow.addView(docs, docsLp);
        commandCard.addView(commandRow, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        root.addView(commandCard, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));

        modeValue = modeMetric.value;
        lastActionValue = lastActionMetric.value;
        pollValue = pollMetric.value;
        return root;
    }

    private void addMetricRow(LinearLayout parent, Metric first, Metric second) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout left = column(first);
        LinearLayout right = column(second);
        LinearLayout.LayoutParams leftLp = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f);
        leftLp.setMargins(0, 0, dp(12), 0);
        left.setLayoutParams(leftLp);
        right.setLayoutParams(new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        row.addView(left);
        row.addView(right);
        parent.addView(row);
    }

    private LinearLayout column(Metric metric) {
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.addView(metric.label);
        column.addView(metric.value);
        return column;
    }

    private void setPill(String value, int fill, int textColor) {
        if (pill == null) return;
        pill.setText(value);
        pill.setTextColor(textColor);
        if (pill.getBackground() instanceof GradientDrawable) {
            ((GradientDrawable) pill.getBackground()).setColor(fill);
        }
    }

    private void render(String resp) {
        if (isFinishing()) return;
        if (resp == null) {
            setStopped("Daemon unreachable");
            return;
        }
        JSONObject payload;
        try {
            payload = new JSONObject(resp);
        } catch (Exception e) {
            setStopped("Invalid daemon response");
            return;
        }
        if (!payload.optBoolean("ok", false)) {
            setStopped(String.valueOf(payload.opt("error")));
            return;
        }
        boolean hasUi = payload.optBoolean("has_ui_automation", false);
        if (hasUi) {
            setPill("● READY · UiAutomation Active", C_OK_BG, C_OK_TEXT);
            oemBanner.setVisibility(View.GONE);
            errorText.setVisibility(View.GONE);
            modeValue.setText("instrumentation");
        } else {
            setPill("● DEGRADED · UiAutomation Unavailable", C_WARN_BG, C_WARN_TEXT);
            oemBanner.setVisibility(View.VISIBLE);
            errorText.setVisibility(View.GONE);
            modeValue.setText("fallback");
        }
        lastActionValue.setText(formatLastAction(
                payload.optString("last_action_mode", "none"),
                payload.optLong("last_action_duration_ms", -1)));
        renderHistory(payload.optJSONArray("history"));
    }

    private void setStopped(String detail) {
        setPill("● STOPPED · Daemon unreachable", C_ERROR_BG, C_ERROR_TEXT);
        oemBanner.setVisibility(View.GONE);
        errorText.setVisibility(View.VISIBLE);
        errorText.setText("Daemon unavailable: " + detail);
        modeValue.setText("—");
        lastActionValue.setText("—");
        pollValue.setText("5s · Auto");
        renderHistory(null);
    }

    private String formatLastAction(String mode, long durationMs) {
        if (mode == null || mode.equals("none") || durationMs < 0) return "—";
        return mode + " · " + durationMs + "ms";
    }

    private void renderHistory(JSONArray history) {
        if (historyContainer == null) return;
        historyContainer.removeAllViews();
        if (history == null || history.length() == 0) {
            historyContainer.addView(text("No actions yet", 11, C_MUTED, false));
            return;
        }
        for (int i = 0; i < history.length(); i++) {
            JSONObject entry;
            try {
                entry = history.getJSONObject(i);
            } catch (Exception e) {
                continue;
            }
            String timestamp = entry.optString("ts", "--:--:--");
            String method = entry.optString("method", "?");
            long durationMs = entry.optLong("duration_ms", -1);
            boolean ok = entry.optBoolean("ok", false);
            String status = ok ? "OK" : "FAIL";
            String row = String.format(Locale.US, "%s  %-10s %4dms  %s", timestamp, method, durationMs, status);
            SpannableString span = new SpannableString(row);
            int statusStart = row.length() - status.length();
            span.setSpan(new ForegroundColorSpan(ok ? C_OK_TEXT : C_ERROR_TEXT),
                    statusStart, statusStart + status.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            TextView rowView = new TextView(this);
            rowView.setText(span);
            rowView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10);
            rowView.setTypeface(Typeface.MONOSPACE);
            rowView.setTextColor(C_ROW_TEXT);
            rowView.setPadding(0, dp(2), 0, dp(2));
            historyContainer.addView(rowView);
        }
    }

    private void refresh() {
        if (!refreshing.compareAndSet(false, true)) return;
        new Thread(new Runnable() {
            @Override public void run() {
                String response = probe();
                handler.post(new Runnable() {
                    @Override public void run() {
                        try {
                            if (!isFinishing()) render(response);
                        } finally {
                            refreshing.set(false);
                        }
                    }
                });
            }
        }, "phonecut-status-refresh").start();
    }

    private String probe() {
        Socket socket = null;
        try {
            socket = new Socket();
            socket.connect(new InetSocketAddress("127.0.0.1", PORT), 800);
            socket.setSoTimeout(1000);
            OutputStreamWriter out = new OutputStreamWriter(socket.getOutputStream(), "UTF-8");
            out.write("{\"cmd\":\"ping\"}\n");
            out.flush();
            BufferedReader in = new BufferedReader(new InputStreamReader(socket.getInputStream(), "UTF-8"));
            return in.readLine();
        } catch (Throwable t) {
            return null;
        } finally {
            if (socket != null) {
                try { socket.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private void copyStartCommand() {
        try {
            ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            clipboard.setPrimaryClip(ClipData.newPlainText("adb start phonecut agent", ADB_START));
            Toast.makeText(this, "Copied start command", Toast.LENGTH_SHORT).show();
        } catch (Throwable t) {
            Toast.makeText(this, "Copy failed: " + t, Toast.LENGTH_SHORT).show();
        }
    }

    private void copyDiagnostics() {
        new Thread(new Runnable() {
            @Override public void run() {
                String response = probe();
                String diagnostics;
                try {
                    JSONObject root = new JSONObject();
                    root.put("agent", "com.phonecut.agent");
                    root.put("version", subtitleLine());
                    root.put("installed_version_code", installedVersionCode());
                    root.put("target_version_code", TARGET_VERSION_CODE);
                    root.put("captured_at", new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.US).format(new Date()));
                    if (response == null) {
                        root.put("ok", false);
                        root.put("error", "daemon unreachable");
                    } else {
                        root.put("ok", true);
                        root.put("daemon", new JSONObject(response));
                    }
                    diagnostics = root.toString();
                } catch (Throwable t) {
                    JSONObject fallback = new JSONObject();
                    try {
                        fallback.put("ok", false).put("error", String.valueOf(t));
                    } catch (Exception ignored) {
                    }
                    diagnostics = fallback.toString();
                }
                final String result = diagnostics;
                handler.post(new Runnable() {
                    @Override public void run() {
                        try {
                            ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                            clipboard.setPrimaryClip(ClipData.newPlainText("phonecut diagnostics", result));
                            Toast.makeText(getApplicationContext(), "Copied diagnostics JSON", Toast.LENGTH_SHORT).show();
                        } catch (Throwable t) {
                            Toast.makeText(getApplicationContext(), "Copy failed: " + t, Toast.LENGTH_SHORT).show();
                        }
                    }
                });
            }
        }, "phonecut-copy-diagnostics").start();
    }

    private void openDocs() {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(DOCS_URL)));
        } catch (Throwable t) {
            Toast.makeText(this, "Could not open docs: " + t, Toast.LENGTH_SHORT).show();
        }
    }

    private String subtitleLine() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            long versionCode = Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
            return getPackageName() + " · v" + info.versionName + " (" + versionCode + ")";
        } catch (Throwable t) {
            return getPackageName() + " · v? (?)";
        }
    }

    private int installedVersionCode() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            return Build.VERSION.SDK_INT >= 28 ? (int) info.getLongVersionCode() : info.versionCode;
        } catch (Throwable t) {
            return 0;
        }
    }

    private final class Metric {
        final TextView label;
        final TextView value;

        Metric(String label, String value) {
            this.label = text(label, 10, C_MUTED, false);
            this.value = text(value, 12, C_TEXT, true);
        }
    }

    private TextView text(String value, float sp, int color, boolean monospace) {
        TextView view = new TextView(this);
        view.setText(value);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        view.setTextColor(color);
        view.setTypeface(monospace ? Typeface.MONOSPACE : Typeface.DEFAULT);
        view.setLineSpacing(0f, 1.15f);
        return view;
    }

    private GradientDrawable rounded(int fill, int radiusDp) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setColor(fill);
        drawable.setCornerRadius(dp(radiusDp));
        return drawable;
    }

    private LinearLayout card(int fill, int strokeColor, int strokeDp, int radiusDp, int paddingDp) {
        GradientDrawable background = new GradientDrawable();
        background.setColor(fill);
        if (strokeDp > 0) background.setStroke(dp(strokeDp), strokeColor);
        background.setCornerRadius(dp(radiusDp));
        LinearLayout card = new LinearLayout(this);
        card.setBackground(background);
        card.setOrientation(LinearLayout.VERTICAL);
        int padding = dp(paddingDp);
        card.setPadding(padding, padding, padding, padding);
        return card;
    }

    private TextView pill(String value, int fill, int textColor) {
        TextView view = new TextView(this);
        view.setText(value);
        view.setTextSize(11);
        view.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        view.setTextColor(textColor);
        view.setGravity(Gravity.CENTER_VERTICAL);
        view.setPadding(dp(10), dp(4), dp(10), dp(4));
        GradientDrawable background = new GradientDrawable();
        background.setColor(fill);
        background.setCornerRadius(dp(999));
        view.setBackground(background);
        return view;
    }

    private Button styledButton(String value, int fill, int textColor, int strokeDp, float sp) {
        Button button = new Button(this);
        button.setText(value);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        button.setTextColor(textColor);
        button.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        button.setAllCaps(false);
        button.setMinHeight(dp(48));
        button.setPadding(dp(16), dp(12), dp(16), dp(12));
        GradientDrawable background = new GradientDrawable();
        background.setColor(fill);
        if (strokeDp > 0) background.setStroke(dp(1), C_STROKE);
        background.setCornerRadius(dp(10));
        button.setBackground(background);
        return button;
    }

    private TextView link(String value) {
        TextView view = text(value, 11, C_ACCENT, false);
        view.setTypeface(Typeface.create(Typeface.DEFAULT, Typeface.BOLD));
        view.setPadding(dp(8), dp(4), dp(8), dp(4));
        return view;
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}