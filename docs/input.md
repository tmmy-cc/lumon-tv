# Game controllers

The browser only reads keyboards, so a gamepad never reaches the page. lumon-server reads the gamepads itself (`crates/server/src/input.rs`) and publishes keys on `GET /api/input` as server-sent events; the UI turns each event into the same key action a keyboard press produces.

- Devices: every two seconds the server reads `/proc/bus/input/devices` and opens the event devices that have a south button or a d-pad. A controller that connects later is picked up within two seconds; one that disconnects ends its reader thread.
- 8BitDo in Switch mode identifies as `Nintendo Switch Pro Controller` (USB id 057e:2009) and is handled by the kernel driver `hid_nintendo`. It must be paired and trusted in BlueZ; it reconnects when a button is pressed.
- Keys: D-pad and left stick give the arrow keys (held directions repeat after 420 ms, then every 110 ms), the right face button (A) and Start give Enter, the bottom face button (B) and Select give Escape. `LUMON_PAD_LAYOUT=xbox` swaps A and B for controllers that report an Xbox layout.
- Verified on the box: the controller connected during a session and drove the UI from the home screen into playback and back.

# Player controls

- The controls appear with the focus on play/pause, whatever key brings them. Select with the controls hidden also pauses or plays; Left and Right also skip back 10 s and ahead 30 s.
- The controls go 10 seconds after the last key from a keyboard, a controller, a remote or the phone remote, unless a player window (audio, subtitles, chapters, information, sleep timer, settings) is open.
- A Skip recap, Skip intro or Next episode button never takes the focus from the controls. With the controls hidden it is the only button and Select runs it; with the controls shown Up reaches it. The subtitles move above it.
