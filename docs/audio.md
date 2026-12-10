# Audio

Sound goes out over HDMI as it is (passthrough); the receiver decodes it. The audio thread in
`crates/aml` (`audio.rs`) writes IEC 61937 bursts to ALSA (`libasound.so.2`, loaded at run time) and tells
the video how long the sound takes to come out, so that the picture starts when the sound is heard.

| Format | Packing (`iec61937.rs`) | Link | Checked against |
|--------|------------------------|------|-----------------|
| Dolby Digital | one frame per burst of 6144 bytes | stereo, sample rate | FFmpeg's spdif muxer, byte for byte |
| Dolby Digital Plus, Atmos in it | six blocks per burst of 24576 bytes | stereo, 4 x sample rate | same |
| DTS core | one frame per burst of 2048, 4096 or 8192 bytes; a DTS-HD extension is left out | stereo, sample rate | same |
| Dolby TrueHD, Atmos in it | MAT frames of 61424 bytes with timing codes and padding, burst of 61440 bytes | eight channels, 192 kHz | same |

Not done: DTS-HD MA and DTS:X (the core plays), sound that is not passed through (AAC, FLAC, PCM and
what the receiver or the settings refuse). A file with only such tracks plays without sound.

## The card

Before the device opens, the mixer controls are set as Kodi's ALSA sink sets them on the S7D:
`HDMITX Audio Source Select` (Spdif_b for Dolby Digital, Dolby Digital Plus and DTS; Tdm_B for TrueHD)
and the codec of `Audio spdif_b format`, `Audio I2S to HDMITX Format` and `Audio spdif format`. The
channel status comes from the device name (`AES0=0x06,AES1=0x82,AES2=0x00,AES3=0x02` for 48 kHz,
`0x0e` for 192 kHz). TrueHD opens `hw:CARD=AMLAUGESOUND,DEV=3` (TDM-B). When the playback ends the controls are set back
to stereo PCM on Spdif_b.

## Which track plays

The default track of the file among the formats that the setting allows and the receiver accepts
(`aud_cap` of the HDMI transmitter); else the first of them. The status carries its name (`EAC3 5.1`),
which the player screen shows.

## Pause, resume, seek

A pause drops what the card has buffered. The resume writes the most recent bursts again from the
position of the picture, so the sound does not skip. A seek flushes the thread and starts at the
timestamp of the video keyframe the demuxer found.

## Sync

The picture starts when the sound is heard: the latency of the card (`snd_pcm_delay` after the
pre-roll) plus a delay per format in milliseconds (Settings > Audio). The receivers decode the formats
in different times; on the box DTS came 300 ms before the picture, so DTS defaults to -300 ms (the picture
starts earlier), Dolby TrueHD to -150 ms (chosen by ear). Dolby Digital measured in step at 0.
