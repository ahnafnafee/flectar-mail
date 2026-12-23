# GPU / VRAM uptick investigation (2026-12-22)

Screenshot: Task Manager, flectar-mail.exe, PID 31488,
CPU 0.06%, Private bytes 0.98 GB, GPU dedicated 0.98 GB.

## Default renderer is CPU

`src/renderer_preferences.rs`: `RendererMode::default() == Cpu`,
`load()` defaults to Cpu on missing/invalid `renderer.json`,
`select_backend()` only picks `femtovg-wgpu` when the saved
preference (or `FLECTAR_RENDERER=gpu`) is Gpu. So in a default
install Slint/Vello allocate no VRAM until the user opts into GPU.

## Only unconditional GPU consumer in a default build

`src/platform/webview2_oob.rs` (Outlook Graph OOB sign-in):
a Chromium WebView2 host window, `ICoreWebView2Environment` +
`ICoreWebView2Controller`, created on a dedicated STA thread.

Leaks / retention:

1. `WindowUserData` is `Box::new`ed, pointer stored in
   `GWLP_USERDATA`. `WM_NCDESTROY` sets the pointer to 0 but
   never frees the Box; the local `user_data` Box is only
   dropped at function exit, after `SetWindowLongPtrW(hwnd, 0)`
   on an already-destroyed HWND.
2. `webview: ICoreWebView2` and `environment:
   ICoreWebView2Environment` locals are held until the end of
   `run_webview2_sta_loop`. Even after `controller.Close()` in
   `WM_DESTROY`, the `webview` COM reference keeps the
   Chromium render/GPU process alive.
3. Every early-return path (`DestroyWindow` + `return`) skips
   the message loop, leaking the controller/environment
   COM references and the `user_data` Box.
4. `user_data_dir` is always `%TEMP%\flectar-mail-webview2-oob`.
   A reused profile keeps the Chromium GPU process pinned
   while the next capture starts, so VRAM accumulates
   ~1 GB per sign-in attempt and is only reclaimed when the
   host process exits.

That matches the screenshot: idle CPU, ~1 GB private bytes
== ~1 GB GPU dedicated, after an Outlook sign-in.

## Secondary: Vello GPU tile cache (GPU mode only)

`src/renderer.rs::render_gpu_inner` creates a new wgpu
texture per tile and keeps it in `tiles: BTreeMap<u32,
RenderedEmailTile>`. Bounded by viewport + 1 overscan tile
each side (~4 tiles), so ~16 MB, not 1 GB — unless
`drain_email_updates` / remote-image updates set
`region_dirty` every frame, repainting all tiles every
frame and letting wgpu hold in-flight textures. Fix by
releasing `PaintBackend::renderer` on `set_suspended` /
`teardown_gpu` (already clears tiles) and by bounding
`device_generation` churn, not by changing the tile size.

## Fix direction

- WebView2: one owner struct that `Close()`s the controller,
  drops `webview` then `environment`, then destroys the
  window, then frees the `user_data` Box in `WM_NCDESTROY`.
  Unique `user_data_dir` per capture (pid + timestamp).
  Log `FLECTAR_WEBVIEW2 gpu_release` on exit.
- GPU renderer: `teardown_gpu()` on suspend; keep CPU
  default. No change to tile geometry.
