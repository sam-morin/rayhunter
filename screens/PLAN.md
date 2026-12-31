# Orbic screen plan

Orbic's own menus are locked inside its software (`qt_daemon`), so Rayhunter
draws its own pages over them and leaves the menus alone. The screen is 128x128
in full color.

Previews: open `index.html` in this folder. They use made-up data.

## 1. First set

- [x] Page drawing code (`daemon/src/display/pages.rs`), with tests and previews
- [x] Orca with moods: swims, sleeps when paused, alarmed after a warning
- [x] Designs for Home, Tower, Signal, Warnings and the full-screen alert
- [x] Pick the look
- [ ] Test on the Orbic, before building the rest on it:
  - [x] Can Rayhunter read the Menu button, and tell it apart from Power?
  - [ ] Does Orbic's software draw over our pages, or make them flicker?
  - [ ] Does the screen wake up when an alert appears? (built, but not seen yet)
  - [ ] How much battery does the animation use? Slow down or stop it if needed
- [x] Feed the pages live data: recording time, warnings, tower, signal, neighbors
- [x] Buttons: next page, dismiss an alert, and a way back to Orbic's screen
- [x] Setting to turn pages on or off, in the config and the web page
- [x] Install it on the Orbic
- [ ] Use it for a few days
- [x] Skip drawing while the screen is off
- [x] Settings page, also on the web page: how long the screen stays on, themes,
      automatic page changes, new tower pop-up

The screen is on when both its `sleep_mode` and `bl_gpio` (the backlight) are 1.
Setting only `sleep_mode` leaves the picture dark. Orbic's software still turns it off about 25 seconds after a press of
Power, so Rayhunter turns it back on if it should stay on.

Buttons on the Orbic: `wps_reset` has two keys (9 and 10), one of them probably
Menu and the other the reset button. `powerkey` (110) and `qpnp_pon` (116) are
power, and must never be taken over.

Loose end: after one of the restarts, Wi-Fi client mode froze right after
connecting. The watchdog fixed it, but took about 2.5 minutes.

## 2. More pages

- [x] Network: Wi-Fi name and address
- [ ] Network: last Towerwatch sync
- [x] QR code that opens the Orbic's web page
- [ ] Choose which pages show, and in what order

- [x] Today: recording time, towers, warnings, dropouts and bookmarks
- [x] Dropouts: when the modem reported no signal for 30 seconds or more
- [x] Storage: free space, recordings, and how many days are left
- [x] Night mode: only a serious warning turns the screen on
- [x] Bookmarks: hold Menu on the Today page, or use the web page

## 3. Fun with towers

- [x] "Unusual tower here", after learning a place for 24 hours. The Wi-Fi
      network tells the place, so a phone's hotspot doesn't count (it's ignored
      after 40 towers)

- [x] Tower collection: remember every tower seen, with a count
- [x] "New tower!" pop-up
- [x] Radar sweep: nearby cells as blips, stronger ones closer to the center
      (strength only, as the Orbic can't tell direction)
- [x] Tower hunt: a large hot/cold signal meter

- [x] Place memory: the phone's location or the Wi-Fi networks nearby tell the
      place, not only the network it's connected to
- [x] Score from 0 to 100 of how suspicious things look, with the reasons
- [x] Location from a phone (OwnTracks app), for Towerwatch's map

## 4. Looks

- [x] Themes: Game Boy green, Matrix, amber terminal
- [ ] Your own GIF as the home page
- [x] Stealth mode: only Orbic's own screen, no alerts. Tap Menu 5 times fast to
      end it (built, not tried on the Orbic yet)

## 5. Towerwatch talks back

- [ ] Towerwatch sends what it knows about the current tower: "new here",
      "seen 212 times", "this tower has moved"
- [ ] Show it on the Tower page and in the alerts
- [ ] Decide how the Orbic checks that messages really come from Towerwatch
- Only works while the Orbic can reach Towerwatch. The rest works without it.

## Rules for all of it

- Recording comes first: a drawing problem must never stop it
- Never rely on color alone, and respect the colorblind setting
- Show "nothing yet" rather than a guess when there's no data
