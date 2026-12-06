// The shared Rust core as Swift sees it (ios/src/lib.rs). This is the app's bridging header.
// bummy_surface, bummy_output and bummy_render belong to the main thread; the rest may be called from any
// thread. Strings are UTF-8.
#include <stddef.h>
#include <stdint.h>

/// The controls layer (a CAMetalLayer) was created or resized (the device was turned); NULL = it is going away.
/// w, h in pixels, scale = pixels per point. Returns NULL, or why bummybend can't run on this device (give it to
/// bummy_free).
char *bummy_surface(void *layer, uint32_t w, uint32_t h, float scale, const char *data_dir);

/// The external (HDMI) display's CAMetalLayer; NULL = unplugged.
void bummy_output(void *layer, uint32_t w, uint32_t h);

/// One frame.
void bummy_render(void);

/// The next thing to do: "open\t<target>", "pick", "rescan", "import", "export", "midi\t<b0>\t<b1>\t<b2>"; NULL
/// when there is none. Give the string to bummy_free.
char *bummy_poll(void);

void bummy_free(char *text);

/// phase: 0 down, 1 move, 2 up, 3 cancel. x, y in pixels of the controls layer.
void bummy_touch(uint64_t id, uint32_t phase, float x, float y);

/// A frame as two planes of YUV 4:2:0 (kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange).
void bummy_frame_nv12(const uint8_t *y, size_t y_len, size_t y_row, const uint8_t *uv, size_t uv_len, size_t uv_row, uint32_t w, uint32_t h);

/// A frame as BGRA pixels (kCVPixelFormatType_32BGRA).
void bummy_frame_bgra(const uint8_t *data, size_t len, size_t row, uint32_t w, uint32_t h);

/// Raw MIDI 1.0 bytes from the controller named `port`.
void bummy_midi(const char *port, const uint8_t *data, size_t len);

/// kind: "sources", "files", "midi", "target", "status", "source", "errors", "patch" (knobs and settings as
/// JSON), "bindings" (a bindings file's text).
void bummy_info(const char *kind, const char *value);

/// The MIDI bindings as the text of a bindings file. Give the string to bummy_free.
char *bummy_bindings(void);

/// The saved input from the last run ("" if none). Give the string to bummy_free.
char *bummy_saved_target(void);

/// Every reference patch through this device's GPU; returns the summary line. Give the string to bummy_free.
char *bummy_selftest(void);
