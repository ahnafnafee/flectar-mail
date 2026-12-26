package com.flectar.mail;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.util.LongSparseArray;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;

public final class OAuthWebViewActivity extends Activity {
    static {
        // A restored activity can start before the app's main window.
        FlectarApplication.loadIfNone();
    }

    private static final String REQUEST_ID = "requestId";
    private static final String AUTH_URL = "authUrl";
    private static final String REDIRECT = "redirect";
    private static final String DOM_SCRIPT = "domScript";

    // Accessed only on the Android main thread.
    private static final LongSparseArray<OAuthWebViewActivity> ACTIVE = new LongSparseArray<>();

    private long requestId;
    private WebView webView;

    static void launch(
            Context context, long requestId, String authUrl, String redirect, String domScript) {
        Intent intent = new Intent(context, OAuthWebViewActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                .putExtra(REQUEST_ID, requestId)
                .putExtra(AUTH_URL, authUrl)
                .putExtra(REDIRECT, redirect)
                .putExtra(DOM_SCRIPT, domScript);
        // This uses the application context, so FlectarActivity cannot mark
        // the transition itself. A launcher change here would close the task.
        LauncherIconChoice.openingOwnScreen();
        try {
            context.startActivity(intent);
        } catch (RuntimeException | LinkageError error) {
            LauncherIconChoice.inFront();
            throw error;
        }
    }

    static void close(long requestId) {
        new Handler(Looper.getMainLooper()).post(() -> {
            OAuthWebViewActivity activity = ACTIVE.get(requestId);
            if (activity != null) {
                activity.finish();
            }
        });
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        requestId = getIntent().getLongExtra(REQUEST_ID, 0L);
        if (!nativeEmbeddedRequestActive(requestId)) {
            finish();
            return;
        }
        ACTIVE.put(requestId, this);
        requireWebView(this::openWebView);
    }

    private void requireWebView(Runnable operation) {
        if (!tryWebView(operation)) {
            unavailable("Android WebView is unavailable");
        }
    }

    // Provider code also runs when configuring, attaching, loading and
    // disposing of the view. Report only the failure type, never a sign-in URL.
    static boolean tryWebView(Runnable operation) {
        try {
            operation.run();
            return true;
        } catch (RuntimeException | LinkageError error) {
            Log.w("flectar-mail", "WebView failure: " + error.getClass().getName());
            return false;
        }
    }

    private void unavailable(String message) {
        // If Back already closed the page, let onDestroy report cancellation.
        if (!isFinishing() && !isDestroyed() && ACTIVE.get(requestId) == this) {
            ACTIVE.remove(requestId);
            nativeEmbeddedResult(requestId, null, message);
            finish();
        }
    }

    private boolean active(WebView view) {
        return view == webView && !isFinishing() && !isDestroyed() && ACTIVE.get(requestId) == this;
    }

    private void openWebView() {
        String redirect = getIntent().getStringExtra(REDIRECT);
        String domScript = getIntent().getStringExtra(DOM_SCRIPT);
        webView = new WebView(this);
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                if (!active(view) || !request.isForMainFrame()) {
                    return false;
                }
                String url = request.getUrl().toString();
                if (!nativeMatchesRedirect(url, redirect)) {
                    return false;
                }
                nativeEmbeddedResult(requestId, url, null);
                finish();
                return true;
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (domScript == null || !active(view) || !isCodePage(url)) {
                    return;
                }
                requireWebView(() -> {
                    if (url.equals(view.getUrl())) {
                        view.evaluateJavascript(domScript,
                                snapshot -> onSnapshot(view, url, snapshot));
                    }
                });
            }

            @Override
            public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
                if (view == webView) {
                    destroyWebView();
                    unavailable("Android WebView closed unexpectedly");
                }
                return true;
            }
        });
        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        showSignInPage();
        webView.loadUrl(getIntent().getStringExtra(AUTH_URL));
    }

    static boolean isCodePage(String url) {
        if (url == null) return false;
        Uri page = Uri.parse(url);
        return "https".equalsIgnoreCase(page.getScheme())
                && "login.microsoftonline.com".equalsIgnoreCase(page.getHost());
    }

    private void onSnapshot(WebView view, String url, String snapshot) {
        if (snapshot == null || !active(view)) return;
        requireWebView(() -> {
            if (url.equals(view.getUrl()) && nativeEmbeddedResult(requestId, snapshot, null)) {
                finish();
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void showSignInPage() {
        Window window = getWindow();
        // Android 15 and later already draw this activity behind the bars.
        if (Build.VERSION.SDK_INT < 35) {
            window.setStatusBarColor(Color.WHITE);
            window.setNavigationBarColor(Color.WHITE);
            if (Build.VERSION.SDK_INT >= 30) {
                window.setDecorFitsSystemWindows(false);
            }
        }
        setContentView(signInFrame(webView));
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = window.getInsetsController();
            if (controller != null) {
                int light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                controller.setSystemBarsAppearance(light, light);
                controller.show(WindowInsets.Type.systemBars());
            }
        } else {
            window.getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
        }
    }

    // Keep the entire browser viewport inside the safe area, including when a
    // provider redirects to a page that does not handle safe-area CSS itself.
    static FrameLayout signInFrame(View content) {
        FrameLayout frame = new FrameLayout(content.getContext());
        frame.setBackgroundColor(Color.WHITE);
        int gap = Math.round(8 * frame.getResources().getDisplayMetrics().density);
        FrameLayout.LayoutParams layout = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        layout.setMargins(gap, gap, gap, gap);
        frame.addView(content, layout);
        // Older Android versions fit the decor and resize it for the keyboard.
        if (Build.VERSION.SDK_INT >= 30) {
            frame.setOnApplyWindowInsetsListener((view, insets) -> {
                // The IME covers the navigation bar. Take the union once.
                Insets safe = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                view.setPadding(safe.left, safe.top, safe.right, safe.bottom);
                return WindowInsets.CONSUMED;
            });
        }
        return frame;
    }

    @Override
    protected void onDestroy() {
        if (ACTIVE.get(requestId) == this) {
            ACTIVE.remove(requestId);
            if (!isChangingConfigurations()) {
                nativeEmbeddedResult(requestId, null, null);
            }
        }
        destroyWebView();
        super.onDestroy();
    }

    private void destroyWebView() {
        WebView old = webView;
        if (old == null) return;
        // Ignore late page and script callbacks, even during detachment.
        webView = null;
        tryWebView(() -> {
            if (old.getParent() instanceof ViewGroup parent) {
                parent.removeView(old);
            }
            old.destroy();
        });
    }

    static native boolean nativeMatchesRedirect(String url, String expectedRedirect);
    static native boolean nativeEmbeddedRequestActive(long requestId);
    static native boolean nativeEmbeddedResult(long requestId, String rawUrlOrDom, String error);
}
