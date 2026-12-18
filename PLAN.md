# Plan

Open work on Lumon TV. What exists is in [README.md](README.md) and the documents under `docs/`.

## Open

1. **Interlaced video.** Nothing in `crates/aml` or the server looks at field order or deinterlaces. Whether the hardware
   decoder copes alone is untested; the task is to play an interlaced MPEG-2, H.264 and VC-1 file and see.
2. **DTS-HD MA and DTS:X.** `pack_dtshd` exists, but its output is not compared with FFmpeg's, and `audio_kind` takes a
   track as DTS-HD only when its name says so. Detect the extension substream in the stream (`has_dtshd_extension`
   already does, and is unused), compare the burst byte for byte with FFmpeg's, and play a real sample through the receiver.
3. **Receiver delays.** All four delays default to 0 and are set by hand. They could be measured with a test clip
   (picture and sound on a recording) for each format on the box's receiver.
4. **The UI over Dolby Vision.** The colours of the player's overlay were checked over HDR10 at 2160p24
   ([docs/lumon-shell.md](docs/lumon-shell.md)), not over Dolby Vision video.
5. **A pinned WebKit.** The patched WebKit (8 patches, about 1,300 added lines, `nix/wpewebkit.nix`) is pinned to 2.54.3. Each nixpkgs
   or upstream update may conflict with `SkiaCompositingLayer*`, which changes with every release; plan a rebuild and a rebase
   of the patches per update ([docs/webkit-glass.md](docs/webkit-glass.md)).

## To measure

- **Fluency.** The last recorded demo ran at 57.8 fps on the display, on the old CoreELEC build; there are no numbers for the
  6.12 image. Measure the heaviest transitions again before changing anything.
- **The cost of a large glass panel.** A 1540x940 panel costs about 19 ms on the frames in which its backdrop changes. A cheaper
  shader variant (8 % less, within 7 levels) was not adopted; measure again with the shell's glass before deciding.
- **Input.** Keyboard, controller (8BitDo in Switch mode) and the phone remote work; a Bluetooth remote has not been tried.
