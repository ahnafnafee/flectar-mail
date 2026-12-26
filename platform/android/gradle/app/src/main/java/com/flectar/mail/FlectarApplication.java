package com.flectar.mail;

import android.app.Application;

/** Registers the app library with ART for activities and background callbacks. */
public final class FlectarApplication extends Application {
    static final String LIBRARY = "flectar_mail_android";

    @Override
    public void onCreate() {
        super.onCreate();
        loadIfNone();
    }

    /**
     * Also called by components that can start in restricted backup mode,
     * when Android skips Application.onCreate. ART makes repeated loads of
     * the same library through this class loader idempotent.
     */
    static void loadIfNone() {
        System.loadLibrary(LIBRARY);
    }
}
