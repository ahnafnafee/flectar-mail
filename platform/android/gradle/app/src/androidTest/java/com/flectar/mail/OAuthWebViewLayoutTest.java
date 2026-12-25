package com.flectar.mail;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.graphics.Insets;
import android.view.View;
import android.view.WindowInsets;
import android.widget.FrameLayout;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.filters.SdkSuppress;
import androidx.test.platform.app.InstrumentationRegistry;

import java.util.concurrent.FutureTask;

import org.junit.Test;
import org.junit.runner.RunWith;

/** Measure the browser viewport without starting a sign-in or loading a page. */
@RunWith(AndroidJUnit4.class)
public final class OAuthWebViewLayoutTest {
    private static void onMainThread(Runnable test) throws Exception {
        FutureTask<Void> task = new FutureTask<>(test, null);
        InstrumentationRegistry.getInstrumentation().runOnMainSync(task);
        task.get();
    }

    private static FrameLayout signInFrame() {
        View content = new View(InstrumentationRegistry.getInstrumentation().getTargetContext());
        return OAuthWebViewActivity.signInFrame(content);
    }

    private static void assertViewport(FrameLayout frame, int left, int top, int right, int bottom) {
        int width = 1080;
        int height = 1800;
        frame.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        frame.layout(0, 0, width, height);
        View content = frame.getChildAt(0);
        int gap = Math.round(8 * frame.getResources().getDisplayMetrics().density);
        assertEquals(left + gap, content.getLeft());
        assertEquals(top + gap, content.getTop());
        assertEquals(width - right - gap, content.getRight());
        assertEquals(height - bottom - gap, content.getBottom());
    }

    @Test
    public void marginsRemainWhenTheSystemAlreadyFitsTheWindow() throws Exception {
        onMainThread(() -> assertViewport(signInFrame(), 0, 0, 0, 0));
    }

    @Test
    @SdkSuppress(minSdkVersion = 30)
    public void barsCutoutAndKeyboardShareSpaceWithoutStacking() throws Exception {
        onMainThread(OAuthWebViewLayoutTest::checkInsetChanges);
    }

    private static void checkInsetChanges() {
        FrameLayout frame = signInFrame();
        WindowInsets bars = new WindowInsets.Builder()
                .setInsets(WindowInsets.Type.statusBars(), Insets.of(0, 64, 0, 0))
                .setInsets(WindowInsets.Type.navigationBars(), Insets.of(0, 0, 0, 40))
                .setInsets(WindowInsets.Type.displayCutout(), Insets.of(56, 86, 0, 0))
                .build();
        assertTrue(frame.dispatchApplyWindowInsets(bars).isConsumed());
        assertViewport(frame, 56, 86, 0, 40);

        WindowInsets keyboard = new WindowInsets.Builder(bars)
                .setInsets(WindowInsets.Type.ime(), Insets.of(0, 0, 0, 620))
                .build();
        frame.dispatchApplyWindowInsets(keyboard);
        frame.dispatchApplyWindowInsets(keyboard);
        assertViewport(frame, 56, 86, 0, 620);

        WindowInsets rotated = new WindowInsets.Builder()
                .setInsets(WindowInsets.Type.statusBars(), Insets.of(0, 64, 0, 0))
                .setInsets(WindowInsets.Type.navigationBars(), Insets.of(0, 0, 72, 0))
                .build();
        frame.dispatchApplyWindowInsets(rotated);
        assertViewport(frame, 0, 64, 72, 0);
    }
}
