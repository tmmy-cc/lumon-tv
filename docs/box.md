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
- The UI is shown by the WPE browser (cog), which is the default engine. `tools/box/lumen.service.d-wpe.conf`, copied to
  `/storage/.config/system.d/lumen.service.d/engine.conf`, makes it rasterise on the GPU. The Ultralight program (`lumon-shell-ultralight`,
  CPU rendering, `UI_ENGINE=ultralight`) is kept but not used for now and is not installed by `install.sh`. `systemctl daemon-reload; systemctl restart lumen` applies it.
- `tools/box/uninstall.sh [host]` removes the marker and the unit files and starts Kodi.
- Test sessions (`tools/wpe/session.sh`) stop Lumon TV, run, and start what the box boots into again (`restore-ui.sh`). They refuse
  to start while a video plays in either player. The programs are copied under another name and moved into place, because the
  running ones cannot be overwritten.

Verified on the box: a reboot comes up in Lumon TV with Kodi inactive, `systemctl start kodi` is refused, Exit to Kodi starts Kodi.
