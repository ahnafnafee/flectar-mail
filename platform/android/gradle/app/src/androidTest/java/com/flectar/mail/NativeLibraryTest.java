package com.flectar.mail;

import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.content.Context;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import dalvik.system.BaseDexClassLoader;

import java.io.BufferedReader;
import java.io.FileReader;
import java.io.IOException;

import org.junit.Test;
import org.junit.runner.RunWith;

@RunWith(AndroidJUnit4.class)
public final class NativeLibraryTest {
    @Test
    public void thePackageHoldsOneAppLibrary() {
        Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
        BaseDexClassLoader loader = (BaseDexClassLoader) context.getClassLoader();
        assertNotNull(loader.findLibrary(FlectarApplication.LIBRARY));
        assertNull(loader.findLibrary("flectar_mail_android_look"));
        assertNull(loader.findLibrary("flectar_mail_entry"));
    }

    @Test
    public void theApplicationLoadsTheAppLibrary() throws IOException {
        // Use the instrumentation process before launching an activity.
        String library = "/lib" + FlectarApplication.LIBRARY + ".so";
        try (BufferedReader maps = new BufferedReader(new FileReader("/proc/self/maps"))) {
            assertTrue("loaded by FlectarApplication", maps.lines()
                    .anyMatch(line -> line.endsWith(library)));
        }
    }
}
