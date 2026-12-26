# odoshi

Klipper-first Rust firmware for the BIQU Panda Bamboo Feeder and 5-way hub.

## Install

You need a feeder with the stock firmware and the Odoshi firmware file. No cable is needed.

1. Take the filament out.
2. Open the feeder's web page. If the feeder is not in your Wi-Fi yet, join the Wi-Fi it offers and open
   `http://192.168.254.1`.
3. Use a normal browser window. In the window that a Mac opens by itself when you join, the update
   button does nothing.
4. Choose the firmware update and pick the Odoshi file. Leave the feeder switched on until it restarts.
5. Set up Wi-Fi as described below. Odoshi does not take over the stock settings.

If an update ever leaves the feeder unable to start, it needs a USB cable to recover. Never connect USB
and the 24 V supply at the same time.

## Wi-Fi

The feeder works without Wi-Fi. With it, a page shows the feeder's status.

**Set it up**

1. Switch the feeder on without filament. A code appears on its screen.
2. Scan the code with your phone and join the Wi-Fi it offers.
3. A page opens. Pick your Wi-Fi and type its password. If no page opens, scan the second code.

The feeder's address is then in the last line of its screen. Open it in a browser to see the status.

No camera? Tap Load to show the name, password and address as text.

**Change it later:** take the filament out and hold Load for three seconds.

**Settings**

The status page links to the settings: your printer's address, and what happens to a print when the
spool runs out. When the printer is idle and its hotend is cold, the feeder releases the
motor after 10 quiet minutes by default. The delay can be changed or disabled in settings;
without a printer connection or known temperatures, the cold timeout does not release it.
A print pause or end still releases the motor immediately.
If your extruder is always loaded hot, you can also have the feeder refill only while the nozzle
is heated. This is off by default.

**Update the firmware**

Open Update on the status page and choose the firmware file. Check the version that the page shows,
then tap Install. The feeder checks the whole file before it switches to it, then restarts with your
settings. During a print, it refuses an update. To go back to the stock firmware, install its file the
same way.

**Good to know**

- The feeder can use 2.4 GHz Wi-Fi only.
- Everyone in your network can see the status and change the settings, and can
  install firmware. There is no login. Nobody can move filament from there.
- Your Wi-Fi password is stored on the feeder without encryption. Someone who has the feeder and a USB
  cable can read it. The same goes for the printer's API key, if you enter one.
