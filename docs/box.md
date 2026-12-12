# Lumon TV as the player of the box

On the CoreELEC box Lumon TV is the player that starts at boot, and Kodi does not start.

- `tools/box/install.sh [host]` copies the server, the shell and the UI to `/storage/wpe/storage`, writes the unit files to
  `/storage/.config/system.d`, sets the marker `/storage/.config/lumen-primary`, stops Kodi and starts Lumon TV. When Lumon TV does
  not answer on `/api/health` within 40 seconds it undoes everything.
- `lumen.service` runs `supervise.sh` with `LUMEN_STANDALONE=1` and no time limit. The supervisor starts `lumen-server` and
  the UI engine, restarts the shell at the display mode a file needs and puts the Dolby Vision engine back to off. The unit
  restarts it when it ends.
- `kodi.target.d/lumen.conf` makes the target the box boots into want `lumen.service`. `kodi.service.d/lumen.conf` gives Kodi
  the conditions `!/storage/.config/lumen-primary` or `/run/lumen-allow-kodi`, so it starts only without the marker or when
  Exit to Kodi allowed it. The unit has no `Conflicts=` with Kodi: a start of Kodi that its condition refuses would still stop it.
- The power dialog's Exit to Kodi runs `exit-to-kodi.sh`: it allows Kodi once, stops Lumon TV and starts Kodi in a transient
  unit. Going back is `systemctl stop kodi; systemctl start lumen`, or a reboot.
- The UI is shown by `lumon-shell` (`crates/lumon-shell`, WPE WebKit's WPE Platform API, GPU rasterisation) from the second root
  filesystem `/storage/wpe-next` (`tools/wpe/build-rootfs-next.sh`). `install.sh` copies it there and installs the drop-in
  `tools/box/lumen.service.d-wpe.conf` as `/storage/.config/system.d/lumen.service.d/engine.conf`, which sets `UI_ENGINE=lumon-shell`.
  Without `/storage/wpe-next` the supervisor uses the WPE browser `cog` from `/storage/wpe`; `UI_ENGINE=cog` chooses it, and
  `UI_ENGINE=ultralight` the Ultralight program `lumon-shell-ultralight`, which is not used and not installed. lumon-shell makes its
  view again when the display refuses a frame, and the supervisor starts it again when it ends. See
  [wpe-on-coreelec.md](wpe-on-coreelec.md); `systemctl daemon-reload; systemctl restart lumen` applies a changed drop-in.
- `tools/box/uninstall.sh [host]` removes the marker and the unit files and starts Kodi.
- Test sessions (`tools/wpe/session.sh`) stop Lumon TV, run, and start what the box boots into again (`restore-ui.sh`). They refuse
  to start while a video plays in either player. The programs are copied under another name and moved into place, because the
  running ones cannot be overwritten.

Verified on the box: a reboot comes up in Lumon TV with Kodi inactive, `systemctl start kodi` is refused, Exit to Kodi starts Kodi.

## Glass over the video: kernel side

`lumen.service` loads `vframe_dmabuf.ko` when it starts and sets `double_write_mode` 3 on `amvdec_h265` and `amvdec_h265_fb`
(`tools/box/video-glass.sh`, drop-in `video-glass.conf`); stopping the service sets it back to 0 and unloads the module.
`install.sh` copies `build/vframe_dmabuf.ko` (built by `tools/kernel/build.sh`) and the drop-in; without the module file the
glass over the video stays translucent. Check with `grep vframe /proc/modules` and `ls -l /dev/vframe_dmabuf`.

## Which UI build goes to the box

`tools/box/install.sh` copies `ui/dist` (`npm run build` in `ui/`). `nix build .#ui` builds the same JavaScript (the bundles are
byte-identical) but only from files that git tracks: it has neither the official format logos (`ui/public/logos/dolby-vision.svg`,
`dolby-atmos.svg`, `auro-3d.svg`, which are not in git) nor the artwork of `tools/fetch-artwork.sh`, so a box that runs it shows
the drawn marks and empty pictures. Deploy from a tree that has those files.
