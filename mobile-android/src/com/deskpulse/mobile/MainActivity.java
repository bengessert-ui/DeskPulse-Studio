package com.deskpulse.mobile;

import android.app.Activity;
import android.app.DownloadManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.text.TextUtils;
import android.view.View;
import android.view.Window;
import android.webkit.DownloadListener;
import android.webkit.JavascriptInterface;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Toast;

public class MainActivity extends Activity {
    private static final String PREFS_NAME = "deskpulse_mobile_prefs";
    private static final String KEY_SERVER_URL = "server_url";
    private static final int FILE_CHOOSER_REQ = 1001;

    private WebView webView;
    private ValueCallback<Uri[]> filePathCallback;
    private String currentServerUrl = "";

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        Window w = getWindow();
        w.setStatusBarColor(Color.parseColor("#0B1020"));
        w.setNavigationBarColor(Color.parseColor("#0B1020"));

        webView = new WebView(this);
        webView.setBackgroundColor(Color.parseColor("#0B1020"));
        setContentView(webView);

        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setAllowFileAccess(true);
        settings.setAllowContentAccess(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        settings.setUserAgentString(settings.getUserAgentString() + " DeskPulseMobile/2.0");

        webView.addJavascriptInterface(new DeskPulseBridge(), "DeskPulseAndroid");

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri uri = request.getUrl();
                if (uri == null) return false;
                String scheme = uri.getScheme();
                if ("deskpulse".equalsIgnoreCase(scheme)) {
                    handleDeepLinkUri(uri);
                    return true;
                }
                return false;
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                if (request != null && request.isForMainFrame()) {
                    String failing = request.getUrl() != null ? request.getUrl().toString() : currentServerUrl;
                    showSetupPage(failing, "PC derzeit nicht erreichbar. Prüfe, ob DeskPulse Studio läuft & Smartphone-Sync aktiv ist.");
                }
            }
        });

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(
                WebView webView,
                ValueCallback<Uri[]> filePathCallback,
                FileChooserParams fileChooserParams
            ) {
                if (MainActivity.this.filePathCallback != null) {
                    MainActivity.this.filePathCallback.onReceiveValue(null);
                }
                MainActivity.this.filePathCallback = filePathCallback;

                Intent intent = new Intent(Intent.ACTION_GET_CONTENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);

                try {
                    startActivityForResult(Intent.createChooser(intent, "Dateien oder Fotos auswählen"), FILE_CHOOSER_REQ);
                } catch (Exception e) {
                    MainActivity.this.filePathCallback = null;
                    Toast.makeText(MainActivity.this, "Dateiauswahl nicht verfügbar", Toast.LENGTH_SHORT).show();
                    return false;
                }
                return true;
            }
        });

        webView.setDownloadListener(new DownloadListener() {
            @Override
            public void onDownloadStart(String url, String userAgent, String contentDisposition, String mimetype, long contentLength) {
                try {
                    DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url));
                    req.setMimeType(mimetype);
                    req.addRequestHeader("User-Agent", userAgent);
                    String fileName = URLUtil.guessFileName(url, contentDisposition, mimetype);
                    req.setTitle(fileName);
                    req.setDescription("Heruntergeladen über DeskPulse Studio");
                    req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
                    req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName);
                    DownloadManager dm = (DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE);
                    if (dm != null) {
                        dm.enqueue(req);
                        Toast.makeText(MainActivity.this, "Download gestartet: " + fileName, Toast.LENGTH_SHORT).show();
                    }
                } catch (Exception e) {
                    try {
                        startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                    } catch (Exception ignored) {}
                }
            }
        });

        if (!handleIntent(getIntent())) {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            String saved = prefs.getString(KEY_SERVER_URL, "");
            if (!TextUtils.isEmpty(saved)) {
                connectToUrl(saved, false);
            } else {
                showSetupPage("", "");
            }
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    private boolean handleIntent(Intent intent) {
        if (intent == null) return false;
        Uri data = intent.getData();
        if (data != null && "deskpulse".equalsIgnoreCase(data.getScheme())) {
            return handleDeepLinkUri(data);
        }
        return false;
    }

    private boolean handleDeepLinkUri(Uri uri) {
        String targetUrl = uri.getQueryParameter("url");
        if (TextUtils.isEmpty(targetUrl)) {
            String host = uri.getQueryParameter("host");
            String port = uri.getQueryParameter("port");
            String token = uri.getQueryParameter("token");
            if (!TextUtils.isEmpty(host)) {
                String p = TextUtils.isEmpty(port) ? "47821" : port;
                targetUrl = "http://" + host + ":" + p + (TextUtils.isEmpty(token) ? "/" : "/?token=" + Uri.encode(token));
            }
        }
        if (!TextUtils.isEmpty(targetUrl)) {
            connectToUrl(targetUrl, true);
            return true;
        }
        return false;
    }

    private String normalizeUrl(String raw) {
        if (raw == null) return "";
        String s = raw.trim();
        if (s.isEmpty()) return "";
        if (!s.startsWith("http://") && !s.startsWith("https://")) {
            s = "http://" + s;
        }
        return s;
    }

    private void connectToUrl(String url, boolean save) {
        String clean = normalizeUrl(url);
        if (clean.isEmpty()) {
            showSetupPage("", "Bitte eine gültige PC-Adresse eingeben.");
            return;
        }
        currentServerUrl = clean;
        if (save) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                .edit()
                .putString(KEY_SERVER_URL, clean)
                .apply();
        }
        webView.loadUrl(clean);
    }

    private String readClipboardTextInternal() {
        try {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null && cm.hasPrimaryClip()) {
                ClipData clip = cm.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    CharSequence txt = clip.getItemAt(0).coerceToText(this);
                    return txt != null ? txt.toString() : "";
                }
            }
        } catch (Exception ignored) {}
        return "";
    }

    private void showSetupPage(String prefillUrl, String errorMessage) {
        String saved = !TextUtils.isEmpty(prefillUrl)
            ? prefillUrl
            : getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_SERVER_URL, "");

        String clip = readClipboardTextInternal();
        if (TextUtils.isEmpty(saved) && clip.startsWith("http://") && clip.contains("token=")) {
            saved = clip.trim();
        }

        String safeSaved = escapeJs(saved);
        String safeErr = escapeJs(errorMessage == null ? "" : errorMessage);

        String html = "<!DOCTYPE html><html lang='de'><head><meta charset='utf-8'/>"
            + "<meta name='viewport' content='width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no'/>"
            + "<style>"
            + "*{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;}"
            + "body{margin:0;min-height:100vh;background:radial-gradient(circle at 20% 10%,rgba(56,189,248,.18),transparent 42%),radial-gradient(circle at 80% 90%,rgba(168,85,247,.16),transparent 45%),#0b1020;color:#f8fafc;display:flex;align-items:center;justify-content:center;padding:20px;}"
            + ".card{width:100%;max-width:410px;background:rgba(15,23,42,.86);border:1px solid rgba(255,255,255,.14);border-radius:22px;padding:24px;box-shadow:0 18px 42px rgba(0,0,0,.55);}"
            + ".brand{display:flex;align-items:center;gap:12px;margin-bottom:16px;}"
            + ".logo{width:42px;height:42px;border-radius:12px;background:linear-gradient(135deg,#6366f1,#38bdf8);display:grid;grid-template-columns:1fr 1fr;gap:4px;padding:9px;box-shadow:0 4px 16px rgba(56,189,248,.4);}"
            + ".logo span{background:#fff;border-radius:2px;}"
            + "h1{margin:0;font-size:20px;font-weight:700;}"
            + ".sub{margin:2px 0 0;font-size:12.5px;color:#94a3b8;}"
            + ".err{display:none;margin:12px 0;padding:10px 12px;border-radius:12px;background:rgba(244,63,94,.16);border:1px solid rgba(244,63,94,.42);color:#fda4af;font-size:12.5px;line-height:1.4;}"
            + "label{display:block;margin:14px 0 6px;font-size:12px;color:#cbd5e1;font-weight:600;}"
            + "input{width:100%;padding:12px 14px;border-radius:12px;border:1px solid rgba(255,255,255,.16);background:rgba(2,6,23,.75);color:#f8fafc;font-size:14px;outline:none;}"
            + "input:focus{border-color:#38bdf8;}"
            + ".btn{width:100%;margin-top:14px;padding:13px;border:none;border-radius:12px;font-size:14px;font-weight:700;cursor:pointer;color:#fff;background:linear-gradient(135deg,#6366f1,#38bdf8);box-shadow:0 6px 20px rgba(56,189,248,.32);}"
            + ".btn-sec{background:rgba(255,255,255,.08);border:1px solid rgba(255,255,255,.14);box-shadow:none;color:#e2e8f0;margin-top:10px;}"
            + ".tip{margin-top:16px;padding:12px;border-radius:12px;background:rgba(56,189,248,.09);border:1px solid rgba(56,189,248,.22);font-size:12px;color:#bae6fd;line-height:1.45;}"
            + "</style></head><body><div class='card'>"
            + "<div class='brand'><div class='logo'><span></span><span></span><span></span><span></span></div>"
            + "<div><h1>DeskPulse Mobile</h1><div class='sub'>Lokaler WLAN-Sync für deinen Windows-11-PC</div></div></div>"
            + "<div id='errBox' class='err'></div>"
            + "<label for='urlInp'>DeskPulse PC-Link (oder IP:Port)</label>"
            + "<input id='urlInp' type='url' placeholder='http://192.168.2.198:47821/?token=123456' autocomplete='off'/>"
            + "<button class='btn' onclick='go()'>⚡ Mit PC verbinden</button>"
            + "<button class='btn btn-sec' onclick='pasteClip()'>📋 Link aus Zwischenablage einfügen</button>"
            + "<div class='tip'><b>Tipp:</b> Scanne den QR-Code in DeskPulse Studio auf deinem PC und tippe dort einfach auf <b>„In DeskPulse App öffnen“</b> — dann verbindet sich diese App automatisch!</div>"
            + "</div><script>"
            + "const inp=document.getElementById('urlInp');inp.value='" + safeSaved + "';"
            + "const err='" + safeErr + "';if(err){const b=document.getElementById('errBox');b.textContent=err;b.style.display='block';}"
            + "function go(){if(inp.value.trim())DeskPulseAndroid.connect(inp.value.trim());}"
            + "function pasteClip(){const t=DeskPulseAndroid.readClipboard();if(t){inp.value=t.trim();if(t.includes('token='))go();}}"
            + "inp.addEventListener('keydown',e=>{if(e.key==='Enter')go();});"
            + "</script></body></html>";

        webView.loadDataWithBaseURL("about:blank", html, "text/html", "utf-8", null);
    }

    private static String escapeJs(String s) {
        if (s == null) return "";
        return s.replace("\\", "\\\\").replace("'", "\\'").replace("\n", "\\n").replace("\r", "");
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == FILE_CHOOSER_REQ && filePathCallback != null) {
            Uri[] results = null;
            if (resultCode == RESULT_OK && data != null) {
                ClipData clip = data.getClipData();
                if (clip != null && clip.getItemCount() > 0) {
                    results = new Uri[clip.getItemCount()];
                    for (int i = 0; i < clip.getItemCount(); i++) {
                        results[i] = clip.getItemAt(i).getUri();
                    }
                } else if (data.getData() != null) {
                    results = new Uri[]{ data.getData() };
                }
            }
            filePathCallback.onReceiveValue(results);
            filePathCallback = null;
        }
    }

    @Override
    public void onBackPressed() {
        if (webView != null && webView.canGoBack()) {
            webView.goBack();
        } else {
            super.onBackPressed();
        }
    }

    private class DeskPulseBridge {
        @JavascriptInterface
        public boolean isNativeApp() {
            return true;
        }

        @JavascriptInterface
        public String getAppVersion() {
            return "2.0.1";
        }

        @JavascriptInterface
        public void connect(final String url) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    connectToUrl(url, true);
                }
            });
        }

        @JavascriptInterface
        public void openServerSettings() {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    showSetupPage(currentServerUrl, "");
                }
            });
        }

        @JavascriptInterface
        public boolean copyClipboard(String text) {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("DeskPulse", text == null ? "" : text));
                    return true;
                }
            } catch (Exception ignored) {}
            return false;
        }

        @JavascriptInterface
        public String readClipboard() {
            return readClipboardTextInternal();
        }

        @JavascriptInterface
        public void vibrate(long ms) {
            try {
                Vibrator v = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
                if (v == null || !v.hasVibrator()) return;
                long dur = Math.max(50, Math.min(3000, ms));
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    v.vibrate(VibrationEffect.createOneShot(dur, VibrationEffect.DEFAULT_AMPLITUDE));
                } else {
                    v.vibrate(dur);
                }
            } catch (Exception ignored) {}
        }

        @JavascriptInterface
        public String getBatteryInfo() {
            try {
                IntentFilter ifilter = new IntentFilter(Intent.ACTION_BATTERY_CHANGED);
                Intent status = registerReceiver(null, ifilter);
                if (status != null) {
                    int level = status.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
                    int scale = status.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
                    int st = status.getIntExtra(BatteryManager.EXTRA_STATUS, -1);
                    boolean charging = (st == BatteryManager.BATTERY_STATUS_CHARGING || st == BatteryManager.BATTERY_STATUS_FULL);
                    int pct = scale > 0 ? Math.round((level * 100f) / scale) : -1;
                    return "{\"level\":" + pct + ",\"charging\":" + (charging ? "true" : "false") + "}";
                }
            } catch (Exception ignored) {}
            return "{}";
        }
    }
}
