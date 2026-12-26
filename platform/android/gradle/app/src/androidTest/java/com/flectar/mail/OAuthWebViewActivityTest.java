package com.flectar.mail;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import android.content.ActivityNotFoundException;
import android.content.ContextWrapper;
import android.content.Intent;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;

/** Exercise sign-in startup and provider failures without navigating to an account. */
@RunWith(AndroidJUnit4.class)
public final class OAuthWebViewActivityTest {
    private static final String SIGN_IN = "https://login.microsoftonline.com/";

    @After
    public void clearPendingIcon() {
        LauncherIconChoice.inFront();
        LauncherIconChoice.takeOnStop(true);
    }

    @Test
    public void openingSignInKeepsTheLauncherTaskAlive() {
        LauncherIconChoice.choose("graphite");
        ContextWrapper context = new ContextWrapper(
                InstrumentationRegistry.getInstrumentation().getTargetContext()) {
            @Override
            public void startActivity(Intent intent) {
                assertEquals(OAuthWebViewActivity.class.getName(),
                        intent.getComponent().getClassName());
                assertNull(LauncherIconChoice.takeOnStop(true));
            }
        };
        OAuthWebViewActivity.launch(context, 1L, SIGN_IN, null, null);
        assertNull(LauncherIconChoice.takeOnStop(true));
        LauncherIconChoice.inFront();
        assertEquals("graphite", LauncherIconChoice.takeOnStop(true));
    }

    @Test
    public void failedLaunchRestoresTheLauncherStateAndReportsToTheBridge() {
        LauncherIconChoice.choose("graphite");
        ContextWrapper context = new ContextWrapper(
                InstrumentationRegistry.getInstrumentation().getTargetContext()) {
            @Override
            public void startActivity(Intent intent) {
                throw new ActivityNotFoundException();
            }
        };
        try {
            OAuthWebViewActivity.launch(context, 1L, SIGN_IN, null, null);
            fail("The native bridge needs the launch error to offer browser sign-in");
        } catch (ActivityNotFoundException expected) {
            assertEquals("graphite", LauncherIconChoice.takeOnStop(true));
        }
    }

    @Test
    public void providerFailuresAllowBrowserFallback() {
        assertTrue(OAuthWebViewActivity.tryWebView(() -> {}));
        assertFalse(OAuthWebViewActivity.tryWebView(() -> { throw new IllegalStateException(); }));
        assertFalse(OAuthWebViewActivity.tryWebView(() -> { throw new UnsatisfiedLinkError(); }));
    }

    @Test
    public void missingOrFederatedPageDoesNotTriggerScriptEvaluation() {
        assertFalse(OAuthWebViewActivity.isCodePage(null));
        assertFalse(OAuthWebViewActivity.isCodePage("about:blank"));
        assertFalse(OAuthWebViewActivity.isCodePage("https://idp.example.org/"));
        assertFalse(OAuthWebViewActivity.isCodePage("http://login.microsoftonline.com/"));
        assertTrue(OAuthWebViewActivity.isCodePage(SIGN_IN));
    }
}
