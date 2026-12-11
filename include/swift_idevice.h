#ifndef SWIFT_IDEVICE_H
#define SWIFT_IDEVICE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Return 0 on success, 1 on failure. If error is non-NULL, each call initializes
// *error to NULL and supplies an owned UTF-8 message on failure. Release it, and
// every string returned through an out-parameter, with swift_idevice_string_free.
// Input strings are borrowed for the duration of the call and must be UTF-8 and
// NUL-terminated. Calls block; they run on a library-owned async runtime.
// Rust unwinding panics are caught at the ABI.

typedef struct swift_idevice_session swift_idevice_session;

// Asked for the PIN the device shows during a first pair-setup. Return a
// NUL-terminated string that stays valid until the next call (or NULL to give
// up). Called on a library thread.
typedef const char *(*swift_idevice_pin_callback)(void *context);

void swift_idevice_string_free(char *value);

// JSON array of {"udid", "connection": "usb"|"network"|"unknown", "address"?}
// as reported by usbmuxd (Apple Mobile Device Service on Windows).
int32_t swift_idevice_list_devices(char **out_json, char **error);

// Makes a remote pairing over USB and writes it to pairing_path, so that
// swift_idevice_session_open_network later needs neither cable nor PIN.
int32_t swift_idevice_pair_usb(
    const char *udid, const char *hostname, const char *pairing_path,
    swift_idevice_pin_callback pin, void *pin_context, char **error);

// The iOS 17+ CoreDevice tunnel, over USB through usbmuxd.
int32_t swift_idevice_session_open_usb(
    const char *udid, swift_idevice_session **out_session, char **error);

// The tunnel over Wi-Fi through lockdown at address (TCP 62078), with the host's
// lockdown pairing record; no usbmuxd involved.
int32_t swift_idevice_session_open_lockdown_tcp(
    const char *address, const char *pairing_record,
    swift_idevice_session **out_session, char **error);

// The tunnel over the network through `_remotepairing._tcp` (port from Bonjour,
// usually 49152). pairing_path holds this host's remote pairing; if it is
// missing or not trusted, the device shows a PIN, read through pin. The file is
// written back after pairing.
int32_t swift_idevice_session_open_network(
    const char *address, uint16_t port, const char *hostname, const char *pairing_path,
    swift_idevice_pin_callback pin, void *pin_context,
    swift_idevice_session **out_session, char **error);

// Stops any debugserver bridges and closes the tunnel. NULL is ignored.
void swift_idevice_session_free(swift_idevice_session *session);

// JSON {"protocolVersion", "uuid", "properties": {...}, "services": [{"name", "port"}]}.
int32_t swift_idevice_session_info(
    swift_idevice_session *session, char **out_json, char **error);

// Mounts the personalized developer disk image from ddi_directory (holding
// Restore/BuildManifest.plist, the images and Firmware/*.trustcache) unless one
// is mounted. Asks Apple's signing server (TSS) for a ticket. *out_mounted
// (optional) is 1 if this call mounted it, 0 if one was already mounted.
int32_t swift_idevice_session_mount_ddi(
    swift_idevice_session *session, const char *ddi_directory,
    uint8_t *out_mounted, char **error);

// Called with bytes done so far and the total.
typedef void (*swift_idevice_progress_callback)(void *context, uint64_t done, uint64_t total);

// Downloads the device's dyld shared cache (com.apple.dt.remoteFetchSymbols) into
// out_directory, each file at its device path. progress may be NULL.
// *out_json is [{"path", "size"}] of the files written.
int32_t swift_idevice_session_fetch_symbols(
    swift_idevice_session *session, const char *out_directory,
    swift_idevice_progress_callback progress, void *progress_context,
    char **out_json, char **error);

// Frees a buffer returned by this library.
void swift_idevice_data_free(uint8_t *data, size_t len);

// Captures the screen as PNG (jpeg = 0) or JPEG (jpeg = 1); free *out_data with
// swift_idevice_data_free.
int32_t swift_idevice_session_screenshot(
    swift_idevice_session *session, uint8_t jpeg,
    uint8_t **out_data, size_t *out_len, char **error);

// Touches the screen at normalized coordinates (0..65535 across width/height):
// a tap when (x2, y2) == (x1, y1), else a drag in steps samples delay_ms apart.
int32_t swift_idevice_session_touch(
    swift_idevice_session *session, uint16_t x1, uint16_t y1,
    uint16_t x2, uint16_t y2, uint32_t steps, uint64_t delay_ms, char **error);

// Taps count points (normalized like swift_idevice_session_touch) in one touch
// session, each held hold_ms and gap_ms apart.
int32_t swift_idevice_session_tap_points(
    swift_idevice_session *session, const uint16_t *xs, const uint16_t *ys,
    size_t count, uint64_t hold_ms, uint64_t gap_ms, char **error);

// Types ASCII text into the focused field through the keyboard path.
int32_t swift_idevice_session_type_text(
    swift_idevice_session *session, const char *text, char **error);

// Presses a hardware button (HID usage page and usage) for hold_ms.
int32_t swift_idevice_session_press_button(
    swift_idevice_session *session, uint32_t usage_page, uint32_t usage,
    uint64_t hold_ms, char **error);

// Launches an installed app with argument_count arguments (arguments may be
// NULL when it is 0); start_suspended stops it before its first instruction for
// a debugger to attach.
int32_t swift_idevice_session_launch(
    swift_idevice_session *session, const char *bundle_id,
    const char *const *arguments, size_t argument_count,
    uint8_t start_suspended, uint8_t kill_existing, uint64_t *out_pid, char **error);

// Listens on 127.0.0.1:port (0 picks one, returned in *out_port) and connects
// each client to the device's debugserver, for lldb's
// `process connect connect://127.0.0.1:<port>`. Lives until the session is freed.
int32_t swift_idevice_session_debugserver_bridge(
    swift_idevice_session *session, uint16_t port, uint16_t *out_port, char **error);

// Receives each test event as one JSON object, e.g.
// {"event":"caseFailed","class":"MathTests","method":"testAdd","message":"...","file":"...","line":7}.
// Events: planStarted, planFinished, suiteStarted, suiteFinished, caseStarted,
// caseFinished (status passed/failed/skipped), caseFailed, log, error.
typedef void (*swift_idevice_event_callback)(void *context, const char *event_json);

// Runs the test bundle of an installed XCTest runner app (bundle executable
// `<Tests>-Runner`, the bundle in PlugIns/<Tests>.xctest) on the device `udid`
// (through usbmuxd), until the test plan ends. `target_bundle_id` names the app
// under test of UI tests, or is NULL; `only_testing` is NULL or a JSON array of
// `Class/method` identifiers; `timeout_seconds` 0 means no limit. `*out_failures`
// counts the failed test cases. `on_event` may be called from another thread.
int32_t swift_idevice_run_xctest(
    const char *udid, const char *runner_bundle_id, const char *target_bundle_id,
    const char *only_testing, uint32_t timeout_seconds,
    swift_idevice_event_callback on_event, void *context,
    uint64_t *out_failures, char **error);

#ifdef __cplusplus
}
#endif

#endif
