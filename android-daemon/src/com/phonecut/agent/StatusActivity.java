package com.phonecut.agent;

import android.app.Activity;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.TextView;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;

public class StatusActivity extends Activity {
    private final Handler handler = new Handler(Looper.getMainLooper());

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_status);
        refresh();
    }

    @Override
    protected void onResume() {
        super.onResume();
        refresh();
    }

    private void refresh() {
        final TextView status = (TextView) findViewById(R.id.status);
        final TextView details = (TextView) findViewById(R.id.details);
        status.setText("Status: checking local daemon (127.0.0.1:9008)...");
        details.setText("");
        new Thread(new Runnable() {
            @Override public void run() {
                final String result = probe();
                handler.post(new Runnable() {
                    @Override public void run() {
                        if (result.startsWith("OK|")) {
                            status.setText("Status: daemon reachable");
                            details.setText(result.substring(3));
                        } else {
                            status.setText("Status: daemon not reachable");
                            details.setText(result + "\n\nThe agent runs as an instrumentation daemon. Start it from phonecut/adb.");
                        }
                    }
                });
            }
        }).start();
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
