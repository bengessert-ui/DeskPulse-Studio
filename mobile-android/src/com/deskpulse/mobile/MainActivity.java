package com.deskpulse.mobile;

import android.app.Activity;
import android.app.DownloadManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.database.Cursor;
import android.graphics.Color;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.provider.OpenableColumns;
import android.text.TextUtils;
import android.view.KeyEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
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

import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.HttpURLConnection;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.net.URLDecoder;
import java.net.URLEncoder;
import java.util.ArrayList;
import java.util.Enumeration;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public class MainActivity extends Activity {
    private static final String PREFS_NAME = "deskpulse_mobile_prefs";
    private static final String KEY_SERVER_URL = "server_url";
    private static final String KEY_SAVED_PCS = "saved_pcs";
    private static final String KEY_KEEP_AWAKE = "keep_awake";
    private static final String KEY_VOL_ROCKER = "vol_rocker";
    private static final String APP_VERSION_NAME = "3.5.0";
    private static final int APP_VERSION_CODE = 12;
    private static final String OBSIDIAN_BG = "#060913";
    private static final int DISCOVERY_PORT = 47822;
    private static final int FILE_CHOOSER_REQ = 1001;

    private WebView webView;
    private ValueCallback<Uri[]> filePathCallback;
    private volatile String currentServerUrl = "";
    private boolean keepAwake = false;
    private boolean volumeRockerPc = false;
    private boolean fullscreenRemoteActive = false;
    private volatile boolean manualSetupMode = false;
    private volatile boolean autoConnectRunning = false;
    private String volumeKeyMode = "off"; // "off", "pc-volume", "slides"

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        Window w = getWindow();
        int obsidianColor = Color.parseColor(OBSIDIAN_BG);
        try {
            if (w != null) {
                w.setStatusBarColor(obsidianColor);
                w.setNavigationBarColor(obsidianColor);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    w.setNavigationBarDividerColor(obsidianColor);
                }
            }
        } catch (Throwable ignored) {}

        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        keepAwake = prefs.getBoolean(KEY_KEEP_AWAKE, false);
        volumeRockerPc = prefs.getBoolean(KEY_VOL_ROCKER, false);
        applyKeepAwake();

        webView = new WebView(this);
        webView.setBackgroundColor(obsidianColor);
        setContentView(webView);

        // Must run AFTER setContentView() so DecorView is installed (avoids NPE on Android 11-15!)
        try {
            if (w != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                WindowInsetsController ctrl = w.getInsetsController();
                if (ctrl != null) {
                    ctrl.setSystemBarsAppearance(
                        0,
                        WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                            | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
                    );
                }
            }
        } catch (Throwable ignored) {}

        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setAllowFileAccess(true);
        settings.setAllowContentAccess(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        settings.setSupportZoom(false);
        settings.setBuiltInZoomControls(false);
        settings.setDisplayZoomControls(false);
        settings.setUserAgentString(settings.getUserAgentString() + " DeskPulseMobile/3.5");

        webView.addJavascriptInterface(new DeskPulseBridge(), "DeskPulseAndroid");

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri uri = request.getUrl();
                if (uri == null) return false;
                if ("deskpulse".equalsIgnoreCase(uri.getScheme())) {
                    handleDeepLinkUri(uri);
                    return true;
                }
                return false;
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                if (request != null && request.isForMainFrame()) {
                    String failing = request.getUrl() != null ? request.getUrl().toString() : currentServerUrl;
                    if (!manualSetupMode) {
                        showReconnectPage(failing);
                        startBackgroundAutoReconnect();
                    } else {
                        showSetupPage(failing, "PC derzeit nicht erreichbar. Prüfe, ob DeskPulse Studio läuft & Smartphone-Sync aktiv ist.");
                    }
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
                String fileName = extractFileNameFromDisposition(contentDisposition, url, mimetype);
                enqueueDownloadInternal(url, fileName, mimetype, userAgent);
            }
        });

        String saved = prefs.getString(KEY_SERVER_URL, "");
        if (!TextUtils.isEmpty(saved)) {
            currentServerUrl = saved;
        }

        if (!handleIntent(getIntent())) {
            if (!TextUtils.isEmpty(saved)) {
                connectToUrl(saved, false);
            } else {
                showSetupPage("", "");
            }
        }
    }

    private void applyKeepAwake() {
        Window w = getWindow();
        if (keepAwake || fullscreenRemoteActive) w.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        else w.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }

    @SuppressWarnings("deprecation")
    private void applyImmersiveMode(boolean enable) {
        Window w = getWindow();
        if (w == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams lp = w.getAttributes();
            lp.layoutInDisplayCutoutMode = enable
                ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
            w.setAttributes(lp);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            w.setDecorFitsSystemWindows(!enable);
            WindowInsetsController ctrl = w.getInsetsController();
            if (ctrl != null) {
                if (enable) {
                    ctrl.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                    ctrl.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                } else {
                    ctrl.show(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                }
            }
        } else {
            View decor = w.getDecorView();
            if (decor != null) {
                if (enable) {
                    decor.setSystemUiVisibility(
                        View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    );
                } else {
                    decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_VISIBLE);
                }
            }
        }
        if (enable) {
            w.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            applyKeepAwake();
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        try {
            if (webView != null) {
                webView.evaluateJavascript("window.__dpCheckAutoUpdate && window.__dpCheckAutoUpdate();", null);
            }
        } catch (Throwable ignored) {}
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && fullscreenRemoteActive) {
            applyImmersiveMode(true);
        }
    }

    private static final Pattern RFC5987_FILENAME = Pattern.compile("(?i)filename\\*\\s*=\\s*(?:UTF-8|utf-8)?'[^']*'\\s*([^;\\r\\n]+)");
    private static final Pattern QUOTED_FILENAME = Pattern.compile("(?i)filename\\s*=\\s*\"([^\"]+)\"");
    private static final Pattern PLAIN_FILENAME = Pattern.compile("(?i)filename\\s*=\\s*([^;\\r\\n\"]+)");

    private static String decodePercentUtf8(String raw) {
        if (raw == null) return "";
        try {
            return URLDecoder.decode(raw.replace("+", "%2B"), "UTF-8");
        } catch (Exception e) {
            return raw;
        }
    }

    private static String sanitizeFileName(String name) {
        if (name == null) return "download";
        String clean = name.trim();
        int slash = Math.max(clean.lastIndexOf('/'), clean.lastIndexOf('\\'));
        if (slash >= 0 && slash < clean.length() - 1) {
            clean = clean.substring(slash + 1);
        }
        clean = clean.replaceAll("[\\\\/:*?\"<>|\\x00-\\x1F]", "_").trim();
        while (clean.startsWith(".")) {
            clean = clean.substring(1).trim();
        }
        if (clean.isEmpty()) return "download";
        if (clean.length() > 180) {
            int dot = clean.lastIndexOf('.');
            if (dot > 0 && clean.length() - dot <= 16) {
                String ext = clean.substring(dot);
                clean = clean.substring(0, 180 - ext.length()) + ext;
            } else {
                clean = clean.substring(0, 180);
            }
        }
        return clean;
    }

    private static String extractFileNameFromDisposition(String contentDisposition, String url, String mimetype) {
        if (!TextUtils.isEmpty(contentDisposition)) {
            Matcher mStar = RFC5987_FILENAME.matcher(contentDisposition);
            if (mStar.find()) {
                String raw = mStar.group(1);
                if (raw != null) {
                    raw = raw.trim();
                    if (raw.startsWith("\"") && raw.endsWith("\"") && raw.length() >= 2) {
                        raw = raw.substring(1, raw.length() - 1);
                    }
                    String decoded = decodePercentUtf8(raw);
                    if (!TextUtils.isEmpty(decoded)) {
                        return sanitizeFileName(decoded);
                    }
                }
            }
            Matcher mQuoted = QUOTED_FILENAME.matcher(contentDisposition);
            if (mQuoted.find()) {
                String raw = mQuoted.group(1);
                if (!TextUtils.isEmpty(raw)) {
                    String decoded = raw.contains("%") ? decodePercentUtf8(raw) : raw;
                    return sanitizeFileName(decoded);
                }
            }
            Matcher mPlain = PLAIN_FILENAME.matcher(contentDisposition);
            if (mPlain.find()) {
                String raw = mPlain.group(1);
                if (!TextUtils.isEmpty(raw)) {
                    String decoded = raw.contains("%") ? decodePercentUtf8(raw.trim()) : raw.trim();
                    return sanitizeFileName(decoded);
                }
            }
        }
        String guessed = URLUtil.guessFileName(url, contentDisposition, mimetype);
        return sanitizeFileName(guessed);
    }

    private String resolveServerUrlWithToken(String relativeOrAbsUrl) {
        if (TextUtils.isEmpty(relativeOrAbsUrl)) return "";
        String target = relativeOrAbsUrl.trim();
        try {
            Uri baseUri = !TextUtils.isEmpty(currentServerUrl) ? Uri.parse(currentServerUrl) : null;
            String token = baseUri != null ? baseUri.getQueryParameter("token") : null;
            if (!target.startsWith("http://") && !target.startsWith("https://")) {
                if (baseUri == null || TextUtils.isEmpty(baseUri.getScheme()) || TextUtils.isEmpty(baseUri.getAuthority())) {
                    return "";
                }
                if (!target.startsWith("/")) {
                    target = "/" + target;
                }
                target = baseUri.getScheme() + "://" + baseUri.getAuthority() + target;
            }
            if (!TextUtils.isEmpty(token)) {
                Uri targetUri = Uri.parse(target);
                boolean sameHost = baseUri != null
                    && baseUri.getAuthority() != null
                    && baseUri.getAuthority().equalsIgnoreCase(targetUri.getAuthority());
                if (sameHost && TextUtils.isEmpty(targetUri.getQueryParameter("token"))) {
                    target += (target.contains("?") ? "&" : "?") + "token=" + URLEncoder.encode(token, "UTF-8");
                }
            }
            return target;
        } catch (Exception e) {
            return target;
        }
    }

    private void enqueueDownloadInternal(String url, String fileName, String mimeType, String userAgent) {
        try {
            DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url));
            if (!TextUtils.isEmpty(mimeType)) {
                req.setMimeType(mimeType);
            }
            if (!TextUtils.isEmpty(userAgent)) {
                req.addRequestHeader("User-Agent", userAgent);
            }
            String safeName = sanitizeFileName(fileName);
            req.setTitle(safeName);
            req.setDescription("Heruntergeladen über DeskPulse Studio");
            req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
            req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, safeName);
            DownloadManager dm = (DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE);
            if (dm != null) {
                dm.enqueue(req);
                Toast.makeText(MainActivity.this, "⬇️ Download gestartet: " + safeName, Toast.LENGTH_SHORT).show();
            } else {
                Toast.makeText(MainActivity.this, "Download-Manager nicht verfügbar", Toast.LENGTH_SHORT).show();
            }
        } catch (Exception e) {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (Exception ignored) {
                Toast.makeText(MainActivity.this, "Download fehlgeschlagen", Toast.LENGTH_SHORT).show();
            }
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (!TextUtils.isEmpty(currentServerUrl) && webView != null) {
            boolean isSlides = "slides".equals(volumeKeyMode);
            boolean isPcVol = !isSlides && ("pc-volume".equals(volumeKeyMode) || volumeRockerPc);
            if (isSlides || isPcVol) {
                int code = event.getKeyCode();
                if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN) {
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        if (isSlides) {
                            final int delta = (code == KeyEvent.KEYCODE_VOLUME_UP) ? 1 : -1;
                            webView.post(new Runnable() {
                                @Override
                                public void run() {
                                    webView.evaluateJavascript("window.__dpOnSlideKey && window.__dpOnSlideKey(" + delta + ");", null);
                                }
                            });
                        } else {
                            final int delta = (code == KeyEvent.KEYCODE_VOLUME_UP) ? 5 : -5;
                            webView.post(new Runnable() {
                                @Override
                                public void run() {
                                    webView.evaluateJavascript("window.__dpStepVolume && window.__dpStepVolume(" + delta + ");", null);
                                }
                            });
                        }
                    }
                    return true;
                }
            }
        }
        return super.dispatchKeyEvent(event);
    }

    private boolean handleIntent(Intent intent) {
        if (intent == null) return false;
        String action = intent.getAction();
        Uri data = intent.getData();

        if (Intent.ACTION_VIEW.equals(action) && data != null && "deskpulse".equalsIgnoreCase(data.getScheme())) {
            return handleDeepLinkUri(data);
        }

        // Native Android Share-to-PC (ACTION_SEND)!
        if (Intent.ACTION_SEND.equals(action)) {
            if (TextUtils.isEmpty(currentServerUrl)) {
                showSetupPage("", "Bitte zuerst einmal mit deinem DeskPulse-PC verbinden, um direkt vom Teilen-Menü zu senden.");
                return true;
            }
            String sharedText = intent.getStringExtra(Intent.EXTRA_TEXT);
            Uri sharedStream = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            connectToUrl(currentServerUrl, false);
            if (sharedStream != null) {
                uploadSharedUriToPc(sharedStream);
            } else if (!TextUtils.isEmpty(sharedText)) {
                sendSharedTextToPc(sharedText);
            }
            return true;
        }
        return false;
    }

    private String getBaseEndpoint(String apiPath) {
        try {
            Uri u = Uri.parse(currentServerUrl);
            String token = u.getQueryParameter("token");
            String base = u.getScheme() + "://" + u.getAuthority() + apiPath;
            if (!TextUtils.isEmpty(token)) {
                base += (apiPath.contains("?") ? "&" : "?") + "token=" + URLEncoder.encode(token, "UTF-8");
            }
            return base;
        } catch (Exception e) {
            return "";
        }
    }

    private void sendSharedTextToPc(final String text) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    String endpoint = getBaseEndpoint("/api/clipboard");
                    if (TextUtils.isEmpty(endpoint)) return;
                    HttpURLConnection conn = (HttpURLConnection) new URL(endpoint).openConnection();
                    conn.setRequestMethod("POST");
                    conn.setDoOutput(true);
                    conn.setConnectTimeout(5000);
                    conn.setReadTimeout(5000);
                    conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                    String json = "{\"text\":\"" + escapeJson(text) + "\"}";
                    byte[] payload = json.getBytes("UTF-8");
                    OutputStream os = conn.getOutputStream();
                    os.write(payload);
                    os.flush();
                    os.close();
                    final int code = conn.getResponseCode();
                    conn.disconnect();
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            if (code == 200) triggerHapticInternal(14, true);
                            Toast.makeText(MainActivity.this,
                                code == 200 ? "✓ An PC-Zwischenablage gesendet!" : "Senden fehlgeschlagen (" + code + ")",
                                Toast.LENGTH_SHORT).show();
                        }
                    });
                } catch (Exception ignored) {}
            }
        }).start();
    }

    private String queryDisplayName(Uri uri) {
        String fallback = "shared-file";
        try {
            ContentResolver cr = getContentResolver();
            Cursor c = cr.query(uri, null, null, null, null);
            if (c != null) {
                try {
                    if (c.moveToFirst()) {
                        int idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                        if (idx >= 0) {
                            String n = c.getString(idx);
                            if (!TextUtils.isEmpty(n)) return n;
                        }
                    }
                } finally {
                    c.close();
                }
            }
        } catch (Exception ignored) {}
        String last = uri.getLastPathSegment();
        return TextUtils.isEmpty(last) ? fallback : last;
    }

    private void uploadSharedUriToPc(final Uri uri) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    String fileName = queryDisplayName(uri);
                    String endpoint = getBaseEndpoint("/api/upload");
                    if (TextUtils.isEmpty(endpoint)) return;
                    InputStream is = getContentResolver().openInputStream(uri);
                    if (is == null) return;
                    ByteArrayOutputStream baos = new ByteArrayOutputStream();
                    byte[] buf = new byte[16384];
                    int read;
                    while ((read = is.read(buf)) != -1) {
                        baos.write(buf, 0, read);
                        if (baos.size() > 50 * 1024 * 1024) break;
                    }
                    is.close();
                    byte[] data = baos.toByteArray();

                    HttpURLConnection conn = (HttpURLConnection) new URL(endpoint).openConnection();
                    conn.setRequestMethod("POST");
                    conn.setDoOutput(true);
                    conn.setConnectTimeout(10000);
                    conn.setReadTimeout(30000);
                    conn.setRequestProperty("Content-Type", "application/octet-stream");
                    conn.setRequestProperty("X-File-Name", URLEncoder.encode(fileName, "UTF-8"));
                    conn.setFixedLengthStreamingMode(data.length);
                    OutputStream os = conn.getOutputStream();
                    os.write(data);
                    os.flush();
                    os.close();
                    final int code = conn.getResponseCode();
                    conn.disconnect();
                    final String fn = fileName;
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            if (code == 200) triggerHapticInternal(16, true);
                            Toast.makeText(MainActivity.this,
                                code == 200 ? "✓ An PC gesendet: " + fn : "Upload fehlgeschlagen (" + code + ")",
                                Toast.LENGTH_LONG).show();
                        }
                    });
                } catch (Exception e) {
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            Toast.makeText(MainActivity.this, "Upload zum PC fehlgeschlagen", Toast.LENGTH_SHORT).show();
                        }
                    });
                }
            }
        }).start();
    }

    private static String escapeJson(String s) {
        if (s == null) return "";
        return s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t");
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

    private void rememberPcUrl(String url) {
        if (TextUtils.isEmpty(url)) return;
        try {
            SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            String raw = prefs.getString(KEY_SAVED_PCS, "");
            String newAuth = "";
            try {
                Uri nu = Uri.parse(url);
                if (nu != null && nu.getAuthority() != null) newAuth = nu.getAuthority().toLowerCase();
            } catch (Exception ignored) {}
            LinkedHashSet<String> set = new LinkedHashSet<String>();
            set.add(url);
            if (!TextUtils.isEmpty(raw)) {
                String[] parts = raw.split("\n");
                for (String p : parts) {
                    String t = p != null ? p.trim() : "";
                    if (t.isEmpty() || set.size() >= 5) continue;
                    if (!newAuth.isEmpty()) {
                        try {
                            Uri pu = Uri.parse(t);
                            if (pu != null && pu.getAuthority() != null && newAuth.equals(pu.getAuthority().toLowerCase())) {
                                continue;
                            }
                        } catch (Exception ignored) {}
                    }
                    set.add(t);
                }
            }
            StringBuilder sb = new StringBuilder();
            for (String s : set) {
                if (sb.length() > 0) sb.append('\n');
                sb.append(s);
            }
            prefs.edit().putString(KEY_SAVED_PCS, sb.toString()).apply();
        } catch (Exception ignored) {}
    }

    private String updateUrlWithToken(String baseUrl, String newToken) {
        if (TextUtils.isEmpty(baseUrl) || TextUtils.isEmpty(newToken)) return baseUrl;
        try {
            Uri u = Uri.parse(baseUrl);
            if (u == null || TextUtils.isEmpty(u.getScheme()) || TextUtils.isEmpty(u.getAuthority())) {
                return baseUrl;
            }
            return u.getScheme() + "://" + u.getAuthority() + "/?token=" + URLEncoder.encode(newToken.trim(), "UTF-8");
        } catch (Exception e) {
            return baseUrl;
        }
    }

    private String tryFetchLanAutoPairToken(String scheme, String authority) {
        if (TextUtils.isEmpty(scheme) || TextUtils.isEmpty(authority)) return "";
        HttpURLConnection conn = null;
        try {
            String url = scheme + "://" + authority + "/api/lan-autopair";
            conn = (HttpURLConnection) new URL(url).openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(1500);
            conn.setReadTimeout(1500);
            int code = conn.getResponseCode();
            if (code >= 200 && code < 300) {
                BufferedReader br = new BufferedReader(new InputStreamReader(conn.getInputStream(), "UTF-8"));
                StringBuilder sb = new StringBuilder();
                String line;
                while ((line = br.readLine()) != null) sb.append(line);
                br.close();
                String body = sb.toString();
                String tok = extractJsonField(body, "token");
                if (!TextUtils.isEmpty(tok)) return tok;
            }
        } catch (Exception ignored) {
        } finally {
            if (conn != null) {
                try { conn.disconnect(); } catch (Exception ignored) {}
            }
        }
        return "";
    }

    private String getSavedPcsJson() {
        try {
            String raw = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_SAVED_PCS, "");
            if (TextUtils.isEmpty(raw)) return "[]";
            String[] parts = raw.split("\n");
            StringBuilder sb = new StringBuilder("[");
            boolean first = true;
            for (String p : parts) {
                String t = p != null ? p.trim() : "";
                if (t.isEmpty()) continue;
                if (!first) sb.append(',');
                first = false;
                sb.append('"').append(escapeJson(t)).append('"');
            }
            sb.append(']');
            return sb.toString();
        } catch (Exception e) {
            return "[]";
        }
    }

    private void runLanDiscovery() {
        new Thread(new Runnable() {
            @Override
            public void run() {
                Map<String, String> found = new LinkedHashMap<String, String>();
                DatagramSocket socket = null;
                try {
                    socket = new DatagramSocket();
                    socket.setBroadcast(true);
                    socket.setSoTimeout(350);
                    byte[] probe = "DESKPULSE_DISCOVER".getBytes("UTF-8");

                    List<InetAddress> targets = new ArrayList<InetAddress>();
                    try { targets.add(InetAddress.getByName("255.255.255.255")); } catch (Exception ignored) {}
                    try {
                        Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
                        while (ifaces != null && ifaces.hasMoreElements()) {
                            NetworkInterface nif = ifaces.nextElement();
                            if (!nif.isUp() || nif.isLoopback()) continue;
                            for (InterfaceAddress ia : nif.getInterfaceAddresses()) {
                                InetAddress bc = ia.getBroadcast();
                                if (bc instanceof Inet4Address && !targets.contains(bc)) {
                                    targets.add(bc);
                                }
                            }
                        }
                    } catch (Exception ignored) {}

                    for (int pass = 0; pass < 2; pass++) {
                        for (InetAddress addr : targets) {
                            try {
                                DatagramPacket p = new DatagramPacket(probe, probe.length, addr, DISCOVERY_PORT);
                                socket.send(p);
                            } catch (Exception ignored) {}
                        }
                        long until = System.currentTimeMillis() + 750;
                        byte[] buf = new byte[1024];
                        while (System.currentTimeMillis() < until) {
                            try {
                                DatagramPacket resp = new DatagramPacket(buf, buf.length);
                                socket.receive(resp);
                                String body = new String(resp.getData(), 0, resp.getLength(), "UTF-8").trim();
                                if (body.startsWith("{") && body.contains("deskpulse-pc")) {
                                    String key = resp.getAddress().getHostAddress();
                                    found.put(key, body);
                                }
                            } catch (SocketTimeoutException ste) {
                                // continue listening until window ends
                            } catch (Exception ignored) {
                                break;
                            }
                        }
                    }
                } catch (Exception ignored) {
                } finally {
                    if (socket != null) {
                        try { socket.close(); } catch (Exception ignored) {}
                    }
                }

                StringBuilder arr = new StringBuilder("[");
                boolean first = true;
                for (String item : found.values()) {
                    if (!first) arr.append(',');
                    first = false;
                    arr.append(item);
                }
                arr.append(']');
                final String payload = arr.toString();
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (webView != null) {
                            webView.evaluateJavascript("window.__dpOnDiscoveredPcs && window.__dpOnDiscoveredPcs(" + payload + ");", null);
                        }
                    }
                });
            }
        }).start();
    }

    private String extractJsonField(String json, String field) {
        if (json == null || field == null) return "";
        String key = "\"" + field + "\"";
        int idx = json.indexOf(key);
        if (idx < 0) return "";
        int colon = json.indexOf(':', idx + key.length());
        if (colon < 0) return "";
        int pos = colon + 1;
        while (pos < json.length() && (json.charAt(pos) == ' ' || json.charAt(pos) == '\t')) pos++;
        if (pos >= json.length()) return "";
        if (json.charAt(pos) == '"') {
            int end = json.indexOf('"', pos + 1);
            return end > pos ? json.substring(pos + 1, end) : "";
        } else {
            int end = pos;
            while (end < json.length() && json.charAt(end) != ',' && json.charAt(end) != '}' && json.charAt(end) != ' ') end++;
            return json.substring(pos, end).trim();
        }
    }

    private String extractSavedToken() {
        try {
            if (!TextUtils.isEmpty(currentServerUrl)) {
                String t = Uri.parse(currentServerUrl).getQueryParameter("token");
                if (!TextUtils.isEmpty(t)) return t;
            }
            String saved = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_SERVER_URL, "");
            if (!TextUtils.isEmpty(saved)) {
                String t = Uri.parse(saved).getQueryParameter("token");
                if (!TextUtils.isEmpty(t)) return t;
            }
        } catch (Exception ignored) {}
        return "";
    }

    private void showReconnectPage(String lastUrl) {
        String hostLabel = "";
        try {
            if (!TextUtils.isEmpty(lastUrl)) {
                Uri u = Uri.parse(lastUrl);
                if (u != null && !TextUtils.isEmpty(u.getAuthority())) {
                    hostLabel = u.getAuthority();
                }
            }
        } catch (Exception ignored) {}
        String safeHost = escapeJs(hostLabel);
        String html = "<!DOCTYPE html><html lang='de'><head><meta charset='utf-8'/>"
            + "<meta name='viewport' content='width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no'/>"
            + "<style>"
            + "*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;}"
            + "body{margin:0;min-height:100vh;background:"
            + "radial-gradient(circle at 18% 12%,rgba(56,189,248,.18),transparent 42%),"
            + "radial-gradient(circle at 84% 86%,rgba(99,102,241,.20),transparent 46%),"
            + "radial-gradient(circle at 52% 48%,rgba(168,85,247,.08),transparent 52%),#060913;"
            + "color:#f8fafc;display:flex;align-items:center;justify-content:center;padding:20px;}"
            + ".card{width:100%;max-width:392px;background:rgba(12,18,36,.78);backdrop-filter:blur(24px) saturate(160%);-webkit-backdrop-filter:blur(24px) saturate(160%);"
            + "border:1px solid rgba(148,163,184,.18);border-radius:26px;padding:26px 22px 22px;text-align:center;"
            + "box-shadow:0 24px 64px rgba(0,0,0,.68),0 0 0 1px rgba(56,189,248,.10),inset 0 1px 0 rgba(255,255,255,.10);}"
            + ".april-pill{display:inline-flex;align-items:center;gap:6px;padding:5px 12px;border-radius:999px;margin-bottom:18px;"
            + "background:linear-gradient(135deg,rgba(56,189,248,.16),rgba(99,102,241,.20),rgba(168,85,247,.16));"
            + "border:1px solid rgba(56,189,248,.34);color:#e0f2fe;font-size:11px;font-weight:700;letter-spacing:.25px;"
            + "box-shadow:0 0 22px rgba(56,189,248,.22),inset 0 1px 0 rgba(255,255,255,.14);}"
            + ".sparkle{color:#38bdf8;text-shadow:0 0 10px rgba(56,189,248,.95),0 0 18px rgba(129,140,248,.8);animation:glw 2.2s ease-in-out infinite;}"
            + "@keyframes glw{0%,100%{opacity:.78;transform:scale(1);}50%{opacity:1;transform:scale(1.18);}}"
            + ".radar{position:relative;width:62px;height:62px;margin:0 auto 16px;display:flex;align-items:center;justify-content:center;}"
            + ".ring1{position:absolute;inset:0;border-radius:50%;border:2.5px solid rgba(56,189,248,.16);border-top-color:#38bdf8;border-right-color:#818cf8;animation:spin 1.05s linear infinite;}"
            + ".ring2{position:absolute;inset:8px;border-radius:50%;border:2px solid rgba(99,102,241,.16);border-bottom-color:#6366f1;animation:spinR 1.7s linear infinite;}"
            + ".core{width:14px;height:14px;border-radius:50%;background:linear-gradient(135deg,#38bdf8,#6366f1);box-shadow:0 0 18px rgba(56,189,248,.85);animation:pls 1.6s ease-in-out infinite;}"
            + "@keyframes spin{to{transform:rotate(360deg);}}"
            + "@keyframes spinR{to{transform:rotate(-360deg);}}"
            + "@keyframes pls{0%,100%{transform:scale(.92);opacity:.82;}50%{transform:scale(1.16);opacity:1;}}"
            + "h2{margin:0 0 6px;font-size:18.5px;font-weight:800;letter-spacing:-.2px;}"
            + ".host{display:none;margin:0 auto 10px;padding:4px 10px;border-radius:999px;background:rgba(6,9,19,.66);border:1px solid rgba(148,163,184,.18);"
            + "color:#bae6fd;font-size:11.5px;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;width:fit-content;max-width:100%;overflow:hidden;text-overflow:ellipsis;}"
            + "p{margin:0 0 14px;font-size:13px;color:#94a3b8;line-height:1.48;}"
            + ".status{margin:0 0 16px;padding:8px 12px;border-radius:12px;background:rgba(56,189,248,.08);border:1px solid rgba(56,189,248,.22);color:#7dd3fc;font-size:11.5px;font-weight:600;}"
            + ".btn{width:100%;padding:13px 14px;border-radius:14px;border:1px solid rgba(148,163,184,.18);background:rgba(255,255,255,.06);color:#e2e8f0;font-size:13.5px;font-weight:700;cursor:pointer;margin-top:8px;transition:transform .12s ease,background .15s ease;}"
            + ".btn:active{transform:scale(.97);}"
            + ".btn.pri{background:linear-gradient(135deg,#4f46e5,#0ea5e9 60%,#38bdf8);border:none;color:#fff;box-shadow:0 10px 26px rgba(56,189,248,.28),inset 0 1px 0 rgba(255,255,255,.24);}"
            + "</style></head><body><div class='card'>"
            + "<div class='april-pill'><span class='sparkle'>✦</span><span>DeskPulse Mobile v3.5 · April KI</span></div>"
            + "<div class='radar'><div class='ring1'></div><div class='ring2'></div><div class='core'></div></div>"
            + "<h2>Verbinde automatisch mit PC…</h2>"
            + "<div id='hostPill' class='host'></div>"
            + "<p>Du bleibst angemeldet (Zero-Logout). DeskPulse erkennt deinen PC automatisch im WLAN und verbindet sofort wieder.</p>"
            + "<div id='reStatus' class='status'>📡 Suche im WLAN (UDP 47822)…</div>"
            + "<button class='btn pri' onclick='try{DeskPulseAndroid.haptic(14);}catch(e){}DeskPulseAndroid.retryAutoConnect()'>🔄 Jetzt erneut verbinden</button>"
            + "<button class='btn' onclick='try{DeskPulseAndroid.haptic(10);}catch(e){}DeskPulseAndroid.openServerSettings()'>🖥️ Anderen PC wählen</button>"
            + "</div><script>"
            + "const h='" + safeHost + "';if(h){const el=document.getElementById('hostPill');el.textContent='🖥️ '+h;el.style.display='inline-block';}"
            + "window.__dpReconnectStatus=function(msg){const s=document.getElementById('reStatus');if(s&&msg)s.textContent=msg;};"
            + "</script></body></html>";
        webView.loadDataWithBaseURL("about:blank", html, "text/html", "utf-8", null);
    }

    private void postReconnectStatus(final String statusText) {
        if (webView == null || TextUtils.isEmpty(statusText)) return;
        final String safe = escapeJs(statusText);
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (webView != null && !manualSetupMode) {
                    webView.evaluateJavascript("window.__dpReconnectStatus && window.__dpReconnectStatus('" + safe + "');", null);
                }
            }
        });
    }

    private void startBackgroundAutoReconnect() {
        if (autoConnectRunning || manualSetupMode) return;
        autoConnectRunning = true;
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    for (int attempt = 0; attempt < 24 && !manualSetupMode; attempt++) {
                        postReconnectStatus("📡 WLAN-Scan #" + (attempt + 1) + " · Suche DeskPulse PC…");
                        // 1. Try UDP 47822 LAN discovery to pick up live PC IP & token automatically
                        DatagramSocket socket = null;
                        String foundUrl = "";
                        try {
                            socket = new DatagramSocket();
                            socket.setBroadcast(true);
                            socket.setSoTimeout(300);
                            byte[] probe = "DESKPULSE_DISCOVER".getBytes("UTF-8");
                            List<InetAddress> targets = new ArrayList<InetAddress>();
                            try { targets.add(InetAddress.getByName("255.255.255.255")); } catch (Exception ignored) {}
                            try {
                                Enumeration<NetworkInterface> ifaces = NetworkInterface.getNetworkInterfaces();
                                while (ifaces != null && ifaces.hasMoreElements()) {
                                    NetworkInterface nif = ifaces.nextElement();
                                    if (!nif.isUp() || nif.isLoopback()) continue;
                                    for (InterfaceAddress ia : nif.getInterfaceAddresses()) {
                                        InetAddress bc = ia.getBroadcast();
                                        if (bc instanceof Inet4Address && !targets.contains(bc)) targets.add(bc);
                                    }
                                }
                            } catch (Exception ignored) {}
                            for (InetAddress addr : targets) {
                                try { socket.send(new DatagramPacket(probe, probe.length, addr, DISCOVERY_PORT)); } catch (Exception ignored) {}
                            }
                            long until = System.currentTimeMillis() + 900;
                            byte[] buf = new byte[1024];
                            while (System.currentTimeMillis() < until) {
                                try {
                                    DatagramPacket resp = new DatagramPacket(buf, buf.length);
                                    socket.receive(resp);
                                    String body = new String(resp.getData(), 0, resp.getLength(), "UTF-8").trim();
                                    if (body.startsWith("{") && body.contains("deskpulse-pc")) {
                                        String ip = extractJsonField(body, "ip");
                                        if (TextUtils.isEmpty(ip)) ip = resp.getAddress().getHostAddress();
                                        String port = extractJsonField(body, "port");
                                        if (TextUtils.isEmpty(port)) port = "47821";
                                        String tok = extractJsonField(body, "token");
                                        if (TextUtils.isEmpty(tok)) tok = extractSavedToken();
                                        if (!TextUtils.isEmpty(ip) && !TextUtils.isEmpty(tok)) {
                                            foundUrl = "http://" + ip + ":" + port + "/?token=" + URLEncoder.encode(tok, "UTF-8");
                                            break;
                                        }
                                    }
                                } catch (SocketTimeoutException ignored) {
                                } catch (Exception ignored) { break; }
                            }
                        } catch (Exception ignored) {
                        } finally {
                            if (socket != null) { try { socket.close(); } catch (Exception ignored) {} }
                        }

                        // 2. Probe discovered PC or saved URL directly (with /api/lan-autopair token refresh on 401/403)
                        String candidate = !TextUtils.isEmpty(foundUrl) ? foundUrl : currentServerUrl;
                        if (!TextUtils.isEmpty(candidate)) {
                            try {
                                Uri u = Uri.parse(candidate);
                                String scheme = u.getScheme();
                                String authority = u.getAuthority();
                                String tok = u.getQueryParameter("token");
                                if (!TextUtils.isEmpty(scheme) && !TextUtils.isEmpty(authority)) {
                                    String healthUrl = scheme + "://" + authority + "/api/app-version"
                                        + (TextUtils.isEmpty(tok) ? "" : "?token=" + URLEncoder.encode(tok, "UTF-8"));
                                    HttpURLConnection conn = (HttpURLConnection) new URL(healthUrl).openConnection();
                                    conn.setConnectTimeout(1500);
                                    conn.setReadTimeout(1500);
                                    int code = conn.getResponseCode();
                                    conn.disconnect();

                                    if (code == 401 || code == 403) {
                                        String freshTok = tryFetchLanAutoPairToken(scheme, authority);
                                        if (!TextUtils.isEmpty(freshTok)) {
                                            candidate = scheme + "://" + authority + "/?token=" + URLEncoder.encode(freshTok, "UTF-8");
                                            code = 200;
                                        }
                                    }

                                    if (code >= 200 && code < 300) {
                                        postReconnectStatus("✓ PC gefunden! Stelle Verbindung her…");
                                        final String target = candidate;
                                        runOnUiThread(new Runnable() {
                                            @Override
                                            public void run() {
                                                triggerHapticInternal(14, true);
                                                connectToUrl(target, true);
                                            }
                                        });
                                        return;
                                    }
                                }
                            } catch (Exception ignored) {}
                        }
                        try { Thread.sleep(2200); } catch (InterruptedException ie) { break; }
                    }
                    postReconnectStatus("PC aktuell offline — tippe oben auf Erneut verbinden.");
                } finally {
                    autoConnectRunning = false;
                }
            }
        }).start();
    }

    private void connectToUrl(String url, boolean save) {
        String clean = normalizeUrl(url);
        if (clean.isEmpty()) {
            showSetupPage("", "Bitte eine gültige PC-Adresse eingeben.");
            return;
        }
        manualSetupMode = false;
        currentServerUrl = clean;
        if (save) {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                .edit()
                .putString(KEY_SERVER_URL, clean)
                .apply();
            rememberPcUrl(clean);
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
        String savedPcsJson = getSavedPcsJson();

        String html = "<!DOCTYPE html><html lang='de'><head><meta charset='utf-8'/>"
            + "<meta name='viewport' content='width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no'/>"
            + "<style>"
            + "*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;}"
            + "body{margin:0;min-height:100vh;background:"
            + "radial-gradient(circle at 14% 8%,rgba(56,189,248,.20),transparent 42%),"
            + "radial-gradient(circle at 88% 88%,rgba(99,102,241,.22),transparent 46%),"
            + "radial-gradient(circle at 78% 18%,rgba(168,85,247,.12),transparent 36%),#060913;"
            + "color:#f8fafc;display:flex;align-items:center;justify-content:center;padding:16px 14px;}"
            + ".card{width:100%;max-width:430px;background:rgba(12,18,36,.78);backdrop-filter:blur(26px) saturate(165%);-webkit-backdrop-filter:blur(26px) saturate(165%);"
            + "border:1px solid rgba(148,163,184,.18);border-radius:26px;padding:22px 20px;"
            + "box-shadow:0 24px 64px rgba(0,0,0,.68),0 0 0 1px rgba(56,189,248,.10),inset 0 1px 0 rgba(255,255,255,.10);}"
            + ".brand{display:flex;align-items:center;gap:12px;margin-bottom:12px;}"
            + ".logo{width:44px;height:44px;border-radius:14px;background:linear-gradient(135deg,#4f46e5,#0ea5e9 60%,#38bdf8);"
            + "display:grid;grid-template-columns:1fr 1fr;gap:4px;padding:10px;flex-shrink:0;"
            + "box-shadow:0 8px 24px rgba(56,189,248,.38),inset 0 1px 0 rgba(255,255,255,.32);}"
            + ".logo span{background:rgba(255,255,255,.96);border-radius:2.5px;}"
            + ".title-row{display:flex;align-items:center;gap:7px;flex-wrap:wrap;}"
            + "h1{margin:0;font-size:19px;font-weight:800;letter-spacing:-.25px;}"
            + ".ver-chip{font-size:10.5px;font-weight:800;padding:2.5px 7px;border-radius:999px;background:rgba(56,189,248,.18);border:1px solid rgba(56,189,248,.38);color:#7dd3fc;}"
            + ".sub{margin:2px 0 0;font-size:11.5px;color:#94a3b8;}"
            + ".april-badge{display:flex;align-items:center;justify-content:space-between;gap:8px;margin:0 0 14px;padding:8px 12px;border-radius:14px;"
            + "background:linear-gradient(135deg,rgba(56,189,248,.14),rgba(99,102,241,.18),rgba(168,85,247,.14));"
            + "border:1px solid rgba(99,102,241,.36);box-shadow:0 0 24px rgba(56,189,248,.15),inset 0 1px 0 rgba(255,255,255,.12);}"
            + ".april-left{display:flex;align-items:center;gap:8px;font-size:12px;font-weight:700;color:#e0f2fe;}"
            + ".sparkle{display:inline-flex;align-items:center;justify-content:center;width:22px;height:22px;border-radius:8px;"
            + "background:linear-gradient(135deg,rgba(56,189,248,.35),rgba(129,140,248,.42));color:#fff;font-size:12px;"
            + "box-shadow:0 0 14px rgba(56,189,248,.65);animation:spGlow 2.4s ease-in-out infinite;}"
            + "@keyframes spGlow{0%,100%{box-shadow:0 0 10px rgba(56,189,248,.5);transform:scale(1);}50%{box-shadow:0 0 20px rgba(129,140,248,.85);transform:scale(1.06);}}"
            + ".april-tag{font-size:10px;font-weight:800;letter-spacing:.35px;text-transform:uppercase;color:#a5b4fc;background:rgba(6,9,19,.52);padding:3px 7px;border-radius:999px;border:1px solid rgba(129,140,248,.32);}"
            + ".err{display:none;margin:10px 0;padding:10px 12px;border-radius:13px;background:rgba(244,63,94,.14);border:1px solid rgba(244,63,94,.38);color:#fda4af;font-size:12px;line-height:1.42;}"
            + ".sec-title{display:flex;align-items:center;justify-content:space-between;gap:8px;margin:14px 0 8px;font-size:12px;color:#bae6fd;font-weight:700;}"
            + ".scan-lbl{display:flex;align-items:center;gap:7px;min-width:0;}"
            + ".pulse-dot{width:8px;height:8px;border-radius:50%;background:#38bdf8;box-shadow:0 0 10px #38bdf8;flex-shrink:0;animation:dotP 1.4s ease-in-out infinite;}"
            + ".pulse-dot.ok{background:#34d399;box-shadow:0 0 10px #34d399;animation:none;}"
            + ".pulse-dot.idle{background:#64748b;box-shadow:none;animation:none;}"
            + "@keyframes dotP{0%,100%{opacity:.4;transform:scale(.85);}50%{opacity:1;transform:scale(1.18);}}"
            + ".pc-list{display:flex;flex-direction:column;gap:8px;margin-bottom:10px;}"
            + ".pc-item{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:12px 13px;border-radius:16px;"
            + "background:linear-gradient(135deg,rgba(56,189,248,.13),rgba(99,102,241,.11));"
            + "border:1px solid rgba(56,189,248,.34);color:#f8fafc;cursor:pointer;text-align:left;width:100%;"
            + "box-shadow:0 6px 20px rgba(0,0,0,.28),inset 0 1px 0 rgba(255,255,255,.10);transition:transform .12s ease,border-color .15s ease,background .15s ease;}"
            + ".pc-item:active{transform:scale(.975);border-color:#38bdf8;background:rgba(56,189,248,.22);}"
            + ".pc-item.saved{background:rgba(255,255,255,.045);border-color:rgba(148,163,184,.18);box-shadow:inset 0 1px 0 rgba(255,255,255,.06);}"
            + ".pc-icon{width:36px;height:36px;border-radius:11px;background:rgba(6,9,19,.56);border:1px solid rgba(56,189,248,.28);display:flex;align-items:center;justify-content:center;font-size:17px;flex-shrink:0;position:relative;}"
            + ".pc-item.saved .pc-icon{border-color:rgba(148,163,184,.2);}"
            + ".pc-live{position:absolute;right:-2px;bottom:-2px;width:9px;height:9px;border-radius:50%;background:#34d399;border:2px solid #0c1224;box-shadow:0 0 8px #34d399;}"
            + ".pc-meta{min-width:0;flex:1;}"
            + ".pc-name{font-size:14px;font-weight:750;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;letter-spacing:-.1px;}"
            + ".pc-ip{font-size:11px;color:#94a3b8;margin-top:2px;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}"
            + ".pc-right{display:flex;align-items:center;gap:5px;flex-shrink:0;}"
            + ".pc-badge{font-size:11px;font-weight:800;padding:5px 10px;border-radius:999px;background:linear-gradient(135deg,rgba(79,70,229,.55),rgba(14,165,233,.55));border:1px solid rgba(56,189,248,.42);color:#f0f9ff;}"
            + ".pc-item.saved .pc-badge{background:rgba(56,189,248,.14);border-color:rgba(56,189,248,.28);color:#7dd3fc;}"
            + ".pc-chev{color:#7dd3fc;font-size:16px;font-weight:700;opacity:.75;}"
            + ".pin-box{display:none;margin:10px 0;padding:14px;border-radius:16px;background:linear-gradient(145deg,rgba(79,70,229,.18),rgba(14,165,233,.12));border:1px solid rgba(99,102,241,.46);box-shadow:inset 0 1px 0 rgba(255,255,255,.10);}"
            + ".divider{height:1px;background:linear-gradient(90deg,transparent,rgba(148,163,184,.22),transparent);margin:14px 0 4px;}"
            + "label{display:block;margin:10px 0 6px;font-size:11.5px;color:#cbd5e1;font-weight:600;}"
            + "input{width:100%;padding:12px 13px;border-radius:13px;border:1px solid rgba(148,163,184,.20);background:rgba(6,9,19,.74);color:#f8fafc;font-size:14px;outline:none;transition:border-color .15s,box-shadow .15s;}"
            + "input:focus{border-color:#38bdf8;box-shadow:0 0 0 3px rgba(56,189,248,.16);}"
            + ".btn{width:100%;margin-top:10px;padding:13px;border:none;border-radius:14px;font-size:14px;font-weight:750;cursor:pointer;color:#fff;"
            + "background:linear-gradient(135deg,#4f46e5,#0ea5e9 58%,#38bdf8);box-shadow:0 10px 26px rgba(56,189,248,.28),inset 0 1px 0 rgba(255,255,255,.24);transition:transform .12s ease;}"
            + ".btn:active{transform:scale(.975);}"
            + ".btn-sec{background:rgba(255,255,255,.06);border:1px solid rgba(148,163,184,.18);box-shadow:none;color:#e2e8f0;}"
            + ".btn-mini{padding:5px 11px;border-radius:999px;border:1px solid rgba(56,189,248,.34);background:rgba(56,189,248,.12);color:#7dd3fc;font-size:11px;font-weight:700;cursor:pointer;flex-shrink:0;}"
            + ".btn-mini:active{transform:scale(.94);}"
            + ".tip{margin-top:14px;padding:11px 12px;border-radius:14px;background:rgba(56,189,248,.07);border:1px solid rgba(56,189,248,.20);font-size:11.5px;color:#bae6fd;line-height:1.48;}"
            + "</style></head><body><div class='card'>"
            + "<div class='brand'><div class='logo'><span></span><span></span><span></span><span></span></div>"
            + "<div><div class='title-row'><h1>DeskPulse Mobile</h1><span class='ver-chip'>v3.5</span></div>"
            + "<div class='sub'>Obsidian Glass · Zero-Logout WLAN · Remote · Stream Deck</div></div></div>"
            + "<div class='april-badge'><div class='april-left'><span class='sparkle'>✦</span><span>April KI · Sprach- &amp; PC-Steuerung bereit</span></div><span class='april-tag'>v3.5</span></div>"
            + "<div id='errBox' class='err'></div>"
            + "<div class='sec-title'><span class='scan-lbl'><span id='scanDot' class='pulse-dot'></span><span id='scanStatus'>Suche DeskPulse-PCs im WLAN…</span></span><button class='btn-mini' type='button' onclick='tap(10);scanLan()'>Neu suchen</button></div>"
            + "<div id='lanList' class='pc-list'></div>"
            + "<div id='pinBox' class='pin-box'>"
            + "<div style='font-size:12.5px;font-weight:700;margin-bottom:8px;color:#e0f2fe' id='pinTargetLbl'>6-stelligen Kopplungs-Code eingeben</div>"
            + "<input id='pinInp' type='tel' inputmode='numeric' maxlength='6' placeholder='123456' style='text-align:center;font-size:21px;letter-spacing:7px;font-weight:800'/>"
            + "<button class='btn' type='button' onclick='connectWithPin()'>⚡ Jetzt koppeln &amp; verbinden</button>"
            + "</div>"
            + "<div id='savedWrap' style='display:none'><div class='sec-title' style='color:#cbd5e1'><span>🕒 Zuletzt verbundene PCs</span></div><div id='savedList' class='pc-list'></div></div>"
            + "<div class='divider'></div>"
            + "<label for='urlInp'>Oder vollständiger PC-Link</label>"
            + "<input id='urlInp' type='url' placeholder='http://192.168.2.198:47821/?token=123456' autocomplete='off'/>"
            + "<button class='btn' type='button' onclick='go()'>⚡ Mit PC verbinden</button>"
            + "<button class='btn btn-sec' type='button' onclick='pasteClip()'>📋 Link aus Zwischenablage einfügen</button>"
            + "<div class='tip'><b>Tipp:</b> Im selben WLAN erscheint dein PC oben automatisch als <b>1-Tap Karte</b>. Falls er nicht sichtbar ist, klicke in DeskPulse Studio auf <b>🛡️ Firewall freigeben</b> oder scanne den QR-Code.</div>"
            + "</div><script>"
            + "function tap(ms){try{DeskPulseAndroid.haptic(ms||12);}catch(e){}}"
            + "function esc(s){return String(s||'').replace(/[&<>\"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','\"':'&quot;',\"'\":'&#39;'}[c]));}"
            + "const inp=document.getElementById('urlInp');inp.value='" + safeSaved + "';"
            + "window.__dpManualSetup=" + (manualSetupMode ? "true" : "false") + ";"
            + "const savedPcs=" + savedPcsJson + ";"
            + "const err='" + safeErr + "';if(err){const b=document.getElementById('errBox');b.textContent=err;b.style.display='block';}"
            + "let pickedPc=null;"
            + "function renderSaved(){if(!savedPcs||!savedPcs.length)return;document.getElementById('savedWrap').style.display='block';const w=document.getElementById('savedList');w.innerHTML='';savedPcs.forEach(u=>{const b=document.createElement('button');b.className='pc-item saved';b.type='button';let host=u;try{host=new URL(u).host;}catch{}"
            + "b.innerHTML='<div class=\"pc-icon\">🖥️</div><div class=\"pc-meta\"><div class=\"pc-name\">'+esc(host)+'</div><div class=\"pc-ip\">Gespeicherter Zugang · Zero-Logout</div></div><div class=\"pc-right\"><span class=\"pc-badge\">1-Tap</span><span class=\"pc-chev\">›</span></div>';"
            + "b.onclick=()=>{tap(14);DeskPulseAndroid.connect(u);};w.appendChild(b);});}"
            + "renderSaved();"
            + "function scanLan(){const d=document.getElementById('scanDot');if(d)d.className='pulse-dot';document.getElementById('scanStatus').textContent='Suche DeskPulse-PCs im WLAN…';try{DeskPulseAndroid.discoverPcs();}catch{}}"
            + "window.__dpOnDiscoveredPcs=function(list){const w=document.getElementById('lanList');const d=document.getElementById('scanDot');w.innerHTML='';if(!list||!list.length){if(d)d.className='pulse-dot idle';document.getElementById('scanStatus').textContent='Kein PC per WLAN-Scan gefunden';return;}if(d)d.className='pulse-dot ok';document.getElementById('scanStatus').textContent=list.length+' DeskPulse-PC'+(list.length===1?' bereit':'s bereit');if(list.length===1&&list[0].token&&!window.__dpManualSetup){tap(14);DeskPulseAndroid.connect('http://'+list[0].ip+':'+list[0].port+'/?token='+encodeURIComponent(list[0].token));return;}list.forEach(pc=>{const b=document.createElement('button');b.className='pc-item';b.type='button';const match=savedPcs.find(u=>u.includes(pc.ip+':'+pc.port)&&u.includes('token='));const instant=Boolean(pc.token||match);"
            + "b.innerHTML='<div class=\"pc-icon\">🖥️<span class=\"pc-live\"></span></div><div class=\"pc-meta\"><div class=\"pc-name\">'+esc(pc.pcName||'DeskPulse PC')+'</div><div class=\"pc-ip\">'+esc(pc.ip)+':'+esc(pc.port)+' · v'+esc(pc.version||'3.5')+'</div></div><div class=\"pc-right\"><span class=\"pc-badge\">'+(instant?'1-Tap ⚡':'PIN 🔑')+'</span><span class=\"pc-chev\">›</span></div>';"
            + "b.onclick=()=>{tap(14);if(pc.token){DeskPulseAndroid.connect('http://'+pc.ip+':'+pc.port+'/?token='+encodeURIComponent(pc.token));return;}if(match){DeskPulseAndroid.connect(match);return;}pickedPc=pc;document.getElementById('pinTargetLbl').textContent='Kopplungs-Code für '+(pc.pcName||pc.ip);document.getElementById('pinBox').style.display='block';const pi=document.getElementById('pinInp');pi.value='';pi.focus();};w.appendChild(b);});};"
            + "function connectWithPin(){if(!pickedPc)return;tap(14);const code=document.getElementById('pinInp').value.trim();if(code.length<4){alert('Bitte 6-stelligen Kopplungs-Code aus DeskPulse Studio eingeben.');return;}DeskPulseAndroid.connect('http://'+pickedPc.ip+':'+pickedPc.port+'/?token='+encodeURIComponent(code));}"
            + "function go(){if(inp.value.trim()){tap(14);DeskPulseAndroid.connect(inp.value.trim());}}"
            + "function pasteClip(){tap(10);const t=DeskPulseAndroid.readClipboard();if(t){inp.value=t.trim();if(t.includes('token='))go();}}"
            + "inp.addEventListener('keydown',e=>{if(e.key==='Enter')go();});"
            + "document.getElementById('pinInp').addEventListener('keydown',e=>{if(e.key==='Enter')connectWithPin();});"
            + "setTimeout(scanLan,220);"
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
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (webView != null) {
            webView.evaluateJavascript(
                "window.__dpOnAndroidBack ? String(window.__dpOnAndroidBack()) : 'false'",
                new ValueCallback<String>() {
                    @Override
                    public void onReceiveValue(String value) {
                        boolean handled = value != null
                            && ("true".equalsIgnoreCase(value.trim()) || "\"true\"".equalsIgnoreCase(value.trim()));
                        if (handled) return;
                        if (fullscreenRemoteActive) {
                            fullscreenRemoteActive = false;
                            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
                            applyImmersiveMode(false);
                            return;
                        }
                        if (webView.canGoBack()) {
                            webView.goBack();
                        } else {
                            MainActivity.super.onBackPressed();
                        }
                    }
                }
            );
        } else {
            super.onBackPressed();
        }
    }

    @SuppressWarnings("deprecation")
    private Vibrator getVibratorCompat() {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                VibratorManager vm = (VibratorManager) getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                if (vm != null) return vm.getDefaultVibrator();
            }
            return (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
        } catch (Throwable ignored) {
            return null;
        }
    }

    @SuppressWarnings("deprecation")
    private void triggerHapticInternal(long ms, boolean preferPredefined) {
        try {
            Vibrator v = getVibratorCompat();
            if (v == null || !v.hasVibrator()) return;
            if (ms <= 0) {
                v.cancel();
                return;
            }
            long dur = Math.max(8, Math.min(3000, ms));
            if (preferPredefined && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && dur <= 28) {
                int effectId;
                if (dur <= 10) {
                    effectId = VibrationEffect.EFFECT_TICK;
                } else if (dur <= 18) {
                    effectId = VibrationEffect.EFFECT_CLICK;
                } else {
                    effectId = VibrationEffect.EFFECT_HEAVY_CLICK;
                }
                try {
                    v.vibrate(VibrationEffect.createPredefined(effectId));
                    return;
                } catch (Exception ignored) {
                    // Fallback to crisp one-shot below
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                int amp = (dur <= 28 && v.hasAmplitudeControl()) ? 190 : VibrationEffect.DEFAULT_AMPLITUDE;
                v.vibrate(VibrationEffect.createOneShot(dur, amp));
            } else {
                v.vibrate(dur);
            }
        } catch (Throwable ignored) {}
    }

    private class DeskPulseBridge {
        @JavascriptInterface
        public boolean isNativeApp() { return true; }

        @JavascriptInterface
        public String getAppVersion() { return APP_VERSION_NAME; }

        @JavascriptInterface
        public int getVersionCode() { return APP_VERSION_CODE; }

        @JavascriptInterface
        public void onTokenRefreshed(final String newToken) {
            if (TextUtils.isEmpty(newToken)) return;
            String base = currentServerUrl;
            if (TextUtils.isEmpty(base)) {
                base = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_SERVER_URL, "");
            }
            String updated = updateUrlWithToken(base, newToken);
            if (!TextUtils.isEmpty(updated) && !updated.equals(base)) {
                currentServerUrl = updated;
                getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                    .edit()
                    .putString(KEY_SERVER_URL, updated)
                    .apply();
                rememberPcUrl(updated);
            }
        }

        @JavascriptInterface
        public void retryAutoConnect() {
            manualSetupMode = false;
            startBackgroundAutoReconnect();
        }

        @JavascriptInterface
        public void setFullscreenLandscape(final boolean enabled) {
            fullscreenRemoteActive = enabled;
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    setRequestedOrientation(enabled
                        ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                        : ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
                    applyImmersiveMode(enabled);
                }
            });
        }

        @JavascriptInterface
        public void setOrientation(final String mode) {
            final String m = mode == null ? "auto" : mode.trim().toLowerCase();
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    if ("landscape".equals(m)) {
                        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
                    } else if ("portrait".equals(m)) {
                        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT);
                    } else {
                        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
                    }
                }
            });
        }

        @JavascriptInterface
        public String getVolumeKeyMode() {
            return volumeKeyMode;
        }

        @JavascriptInterface
        public void setVolumeKeyMode(final String mode) {
            String m = mode == null ? "off" : mode.trim().toLowerCase();
            if ("slides".equals(m) || "pc-volume".equals(m) || "off".equals(m)) {
                volumeKeyMode = m;
            } else {
                volumeKeyMode = "off";
            }
        }

        @JavascriptInterface
        public void downloadFile(final String relativeOrAbsUrl, final String suggestedFileName, final String mimeType) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    String targetUrl = resolveServerUrlWithToken(relativeOrAbsUrl);
                    if (TextUtils.isEmpty(targetUrl)) {
                        Toast.makeText(MainActivity.this, "Download fehlgeschlagen: Ungültige URL", Toast.LENGTH_SHORT).show();
                        return;
                    }
                    String safeMime = !TextUtils.isEmpty(mimeType) ? mimeType.trim() : "application/octet-stream";
                    String fileName = !TextUtils.isEmpty(suggestedFileName)
                        ? sanitizeFileName(suggestedFileName)
                        : extractFileNameFromDisposition(null, targetUrl, safeMime);
                    String ua = webView != null ? webView.getSettings().getUserAgentString() : "DeskPulseMobile/3.5";
                    enqueueDownloadInternal(targetUrl, fileName, safeMime, ua);
                }
            });
        }

        @JavascriptInterface
        public void discoverPcs() {
            runLanDiscovery();
        }

        @JavascriptInterface
        public boolean canInstallUpdates() {
            try {
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true;
                return getPackageManager().canRequestPackageInstalls();
            } catch (Throwable ignored) {
                return false;
            }
        }

        @JavascriptInterface
        public void installApkUpdate(final String relativeOrAbsUrl) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                boolean allowed = false;
                try {
                    allowed = getPackageManager().canRequestPackageInstalls();
                } catch (Throwable ignored) {}
                if (!allowed) {
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            Toast.makeText(MainActivity.this, "Bitte 'Aus dieser Quelle zulassen' für Auto-Updates aktivieren", Toast.LENGTH_LONG).show();
                            try {
                                Intent permIntent = new Intent(
                                    android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                    Uri.parse("package:" + getPackageName())
                                );
                                permIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                                startActivity(permIntent);
                            } catch (Throwable ex) {
                                Toast.makeText(MainActivity.this, "Einstellung konnte nicht geöffnet werden", Toast.LENGTH_SHORT).show();
                            }
                        }
                    });
                    return;
                }
            }
            new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        String target = relativeOrAbsUrl;
                        if (TextUtils.isEmpty(target)) target = "/download/deskpulse-mobile.apk";
                        if (target.startsWith("/")) {
                            if (TextUtils.isEmpty(currentServerUrl)) throw new Exception("No PC connected");
                            Uri base = Uri.parse(currentServerUrl);
                            target = base.getScheme() + "://" + base.getAuthority() + target;
                        }
                        runOnUiThread(new Runnable() {
                            @Override
                            public void run() {
                                Toast.makeText(MainActivity.this, "⬇️ Lade DeskPulse App-Update…", Toast.LENGTH_SHORT).show();
                            }
                        });
                        HttpURLConnection conn = (HttpURLConnection) new URL(target).openConnection();
                        conn.setInstanceFollowRedirects(true);
                        conn.setConnectTimeout(15000);
                        conn.setReadTimeout(45000);
                        int code = conn.getResponseCode();
                        if (code < 200 || code >= 300) throw new Exception("HTTP " + code);
                        File outFile = new File(getCacheDir(), "deskpulse-update.apk");
                        InputStream is = conn.getInputStream();
                        FileOutputStream fos = new FileOutputStream(outFile);
                        byte[] buf = new byte[16384];
                        int n;
                        while ((n = is.read(buf)) != -1) {
                            fos.write(buf, 0, n);
                        }
                        fos.flush();
                        fos.close();
                        is.close();
                        conn.disconnect();

                        runOnUiThread(new Runnable() {
                            @Override
                            public void run() {
                                try {
                                    Uri apkUri = Uri.parse("content://com.deskpulse.mobile.apkprovider/update.apk");
                                    Intent intent = new Intent(Intent.ACTION_VIEW);
                                    intent.setDataAndType(apkUri, "application/vnd.android.package-archive");
                                    intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
                                    startActivity(intent);
                                } catch (Exception ex) {
                                    Toast.makeText(MainActivity.this, "Update-Installation fehlgeschlagen: " + ex.getMessage(), Toast.LENGTH_LONG).show();
                                }
                            }
                        });
                    } catch (final Exception e) {
                        runOnUiThread(new Runnable() {
                            @Override
                            public void run() {
                                Toast.makeText(MainActivity.this, "Update-Download fehlgeschlagen", Toast.LENGTH_LONG).show();
                            }
                        });
                    }
                }
            }).start();
        }

        @JavascriptInterface
        public boolean getKeepAwake() { return keepAwake; }

        @JavascriptInterface
        public void setKeepAwake(final boolean enabled) {
            keepAwake = enabled;
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().putBoolean(KEY_KEEP_AWAKE, enabled).apply();
            runOnUiThread(new Runnable() {
                @Override
                public void run() { applyKeepAwake(); }
            });
        }

        @JavascriptInterface
        public boolean getVolumeRockerPc() { return volumeRockerPc; }

        @JavascriptInterface
        public void setVolumeRockerPc(final boolean enabled) {
            volumeRockerPc = enabled;
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().putBoolean(KEY_VOL_ROCKER, enabled).apply();
        }

        @JavascriptInterface
        public void connect(final String url) {
            runOnUiThread(new Runnable() {
                @Override
                public void run() { connectToUrl(url, true); }
            });
        }

        @JavascriptInterface
        public void openServerSettings() {
            manualSetupMode = true;
            runOnUiThread(new Runnable() {
                @Override
                public void run() { showSetupPage(currentServerUrl, ""); }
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
        public void haptic(int ms) {
            triggerHapticInternal(ms <= 0 ? 12 : ms, true);
        }

        @JavascriptInterface
        public void vibrate(long ms) {
            triggerHapticInternal(ms, ms > 0 && ms <= 28);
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
