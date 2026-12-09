# Game controllers

The browser only reads keyboards, so a gamepad never reaches the page. lumen-server reads the gamepads itself (`crates/server/src/input.rs`) and publishes keys on `GET /api/input` as server-sent events; the UI turns each event into the same key action a keyboard press produces.

- Devices: every two seconds the server reads `/proc/bus/input/devices` and opens the event devices that have a south button or a d-pad. A controller that connects later is picked up within two seconds; one that disconnects ends its reader thread.
- 8BitDo in Switch mode identifies as `Nintendo Switch Pro Controller` (USB id 057e:2009) and is handled by the kernel driver `hid_nintendo`. It must be paired and trusted in BlueZ; it reconnects when a button is pressed.
- Keys: D-pad and left stick give the arrow keys (held directions repeat after 420 ms, then every 110 ms), the right face button (A) and Start give Enter, the bottom face button (B) and Select give Escape. `LUMEN_PAD_LAYOUT=xbox` swaps A and B for controllers that report an Xbox layout.
- Verified on the box: the controller connected during a session and drove the UI from the home screen into playback and back.
