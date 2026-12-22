# Audio

Sound goes out over HDMI as it is (passthrough); the receiver decodes it. The audio thread in
`crates/aml` (`audio.rs`) writes IEC 61937 bursts to ALSA (`libasound.so.2`, loaded at run time) and reports
the position of the card, which the picture follows.

| Format | Packing (`iec61937.rs`) | Link | Checked against |
|--------|------------------------|------|-----------------|
| Dolby Digital | one frame per burst of 6144 bytes | stereo, sample rate | FFmpeg's spdif muxer, byte for byte |
| Dolby Digital Plus, Atmos in it | six blocks per burst of 24576 bytes | stereo, 4 x sample rate | same |
| DTS core | one frame per burst of 2048, 4096 or 8192 bytes; a DTS-HD extension is left out | stereo, sample rate | same |
| Dolby TrueHD, Atmos in it | MAT frames of 61424 bytes with timing codes and padding, burst of 61440 bytes | eight channels, 192 kHz | same |

Decoded sound (AAC, FLAC, PCM and the formats the receiver or the settings refuse) goes through `lavc_audio.rs`, with downmix and night mode.

DTS-HD MA, DTS:X and DTS-HD High Resolution have a packer (`pack_dtshd`: IEC 61937-5 type 4, a 32768-byte burst at 192 kHz, eight channels). It is checked against FFmpeg's output (`-dtshd_rate 768000 -f spdif`), byte for byte, on a DTS-HD MA film, a DTS:X clip and a High Resolution clip; a receiver plays DTS-HD MA with it.

Whether a DTS track is DTS-HD is read from its packets, not from its name (`probe_dts` looks at the first ones when the file is opened): a packet with an extension substream (`0x64582025`) is DTS-HD, and the lossless marker in it (XLL, `0x41A29547`) makes it Master Audio or DTS:X; without it the track is High Resolution. DTS:X cannot be told from Master Audio by these markers, and does not need to be: both go the same way. Only a track that could not be probed falls back to its name ("hra" or "high res": High Resolution; "hd" or "dts:x": Master Audio). The demo clips of the Kodi wiki have no track names at all, and before this change played as the DTS core.

## The card

Before the device opens, the mixer controls are set for the S7D as follows:
`HDMITX Audio Source Select` (Spdif_b for Dolby Digital, Dolby Digital Plus and DTS; Tdm_B for TrueHD)
and the codec of `Audio spdif_b format`, `Audio I2S to HDMITX Format` and `Audio spdif format` (item 2 Dolby Digital, 3 DTS, 4 Dolby Digital Plus, 7 Dolby TrueHD, 8 DTS-HD MA; item 5, which the kernel names DTS-HD, gives no sound from a receiver for DTS-HD MA, DTS:X or High Resolution: all three take 8). The
channel status comes from the device name (`AES0=0x06,AES1=0x82,AES2=0x00,AES3=0x02` for 48 kHz,
`0x0e` for 192 kHz). TrueHD opens `hw:CARD=AMLAUGESOUND,DEV=3` (TDM-B). When the playback ends the controls are set back
to stereo PCM on Spdif_b.

## Which track plays

The default track of the file among the formats that the setting allows and the receiver accepts
(`aud_cap` of the HDMI transmitter); else the first of them. The status carries its name (`EAC3 5.1`),
which the player screen shows.

## Pause, resume, seek

Start, resume, seek and a change of the track all begin the same way: the sound is queued (190 ms), the card
gets silence until the first picture can be on the link, then the bursts, and the clock of the picture is set
from the position the card reports. A pause drops what the card has buffered and the resume writes the bursts
again from the position of the picture. A seek forgets everything queued and played, since the file is read again
from the target. Sound that is not there within 700 ms joins the running pictures at their position, and a hole in
the timestamps is filled with silence.

## Sync

The sound is the master, as usual for passed-through sound; the picture follows it (`avsync.rs`).

- **Position of the sound.** After each burst: the timestamp of its end less `snd_pcm_delay`. The delay covers the
  buffer (200 ms) and the DMA FIFO, which the driver reports. It ends at the HDMI link; the decoding time of the
  receiver is not in it.
- **Clock.** It runs on the system time from that position. The error against the position is averaged for a second;
  half of it is corrected, at most 10 ms at a time. An error above 40 ms (an underrun) is measured again for 100 ms
  and then taken over whole.
- **Release of a frame.** A frame handed to the video layer is taken at the next refresh and on the link one later, so
  it is released two refreshes ahead, 2 ms after a refresh (`vblank.rs` reads them from the DRM device). The cadence
  is kept until it is 0.65 refreshes off, so timestamps between two refreshes do not alternate. A frame that is
  late gives way when the next one is due.
- **Receiver delay.** Per format, in milliseconds (Settings > Audio): how much later than on the link the sound is heard,
  less the delay of the display. A plus shows the picture later.

The delay of every format is 0 by default. Earlier builds shipped values set by eye and by ear (Dolby Digital 250 ms, DTS -50 ms,
TrueHD 100 ms); none of them was measured, and the receiver of the developer cannot report its latency.

The EDID of the receiver (DENON-AVRHD) has no latency fields: bits 7 and 6 of byte 8 of the HDMI block are 0 and
`lipsync_cap` reads `0, 0`, so the delays cannot be read from it.

A settings file without the key `delaysFromSoundCard` holds delays that count from a picture 250 ms later; they are
converted when it is loaded.

The server log has a line every 720 frames with the frames skipped and the distance between picture and sound, and
one for each correction of the clock of a millisecond or more.
