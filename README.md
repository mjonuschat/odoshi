# odoshi

Klipper-first Rust firmware for the BIQU Panda Bamboo Feeder and 5-way hub.

[Install](#install) · [Using the feeder](#using-the-feeder) · [Wi-Fi and printer](#wi-fi-and-printer) ·
[When it stops](#when-the-feeder-stops) · [Back to BIQU](#back-to-the-biqu-firmware)

## Features

| Feature | What it does |
| --- | --- |
| **Buffered feeding** | Refills the buffer as the printer empties it |
| **Easy loading** | Pulls inserted filament in, then loads and unloads with a button |
| **Clog detection** | Pauses the print when the printer uses filament and the buffer does not move |
| **Tangle and jam detection** | Stops when the spool or the filament gets stuck |
| **Spool end** | Pauses at once, or after a length you choose |
| **Klipper** | Connects through Moonraker, with no macros or printer config |
| **Screen and beeps** | Say why the feeder stopped |
| **Web pages** | Status, settings and updates, with Wi-Fi setup by QR code |

## Install

You need a feeder with the stock firmware. No cable is needed.

1. Download `odoshi-VERSION.bin` from the
   [latest release](https://github.com/mjonuschat/odoshi/releases/latest).
2. Take the filament out of the feeder.
3. Open the feeder's web page. If the feeder is not in your Wi-Fi yet, join the Wi-Fi it offers and
   open `http://192.168.254.1` in a normal browser window.
4. Choose the firmware update and pick the Odoshi file. Leave the feeder on until it restarts.
5. [Set up Wi-Fi](#wi-fi-and-printer). Your stock settings are not carried over.

> [!NOTE]
> On a Mac, the update button does nothing in the window that opens by itself when you join the Wi-Fi.

> [!WARNING]
> Never connect USB and the 24 V supply at the same time. If an update leaves the feeder unable to
> start, you need a USB cable to recover.

## Using the feeder

A press while the screen is dark only wakes it.

**Load**

1. Push the filament into the inlet and wait for `READY`.
2. Tap **Load**. The filament travels to your printer.
3. Load the extruder at the printer. The screen shows `FEEDING`.

**Unload**

1. If the screen shows `FEEDING`, tap **Load** to let go of the filament.
2. Unload at the printer.
3. Tap **Retract**.

A tap on either button stops a movement.

**Spool end.** The feeder pushes the last of the filament out of its gear. With a
[printer connected](#wi-fi-and-printer), it can pause a print instead, as set on the settings page:

| Setting | What happens |
| --- | --- |
| **Pause at once** (default) | The end stays in the gear. Unload at the printer and tap **Retract**, or tap **Load** to push it into the tube. |
| **Pause after a length** | The print goes on for that length. Keep it shorter than your tube. |

## Wi-Fi and printer

The feeder works without Wi-Fi. To get the web pages:

1. Switch the feeder on without filament. A code appears on its screen.
2. Scan it and join the Wi-Fi it offers. To see the name and password as text, tap **Load**.
3. Pick your Wi-Fi on the page that opens. If none opens, scan the second code.

The feeder's address is in the last line of its screen. To change the Wi-Fi later, take the filament
out and hold **Load** for three seconds. Only 2.4 GHz works.

**Connect your printer** on the settings page with its address, and its API key if it asks for one.
The port is Moonraker's 7125 unless you changed it. The feeder then:

- pauses the print when the spool runs out or the feeder stops,
- detects clogs,
- switches its motor off when a print pauses or ends, and takes hold again when it goes on.

It sees only what Klipper counts as a print, such as a file started from the web interface. A macro
that extrudes on its own does not count.

| Setting | Default | What it does |
| --- | --- | --- |
| Let go when idle and cold | 10 minutes | Switches the motor off |
| Refill only while the nozzle is heated | Off | For extruders that are always loaded hot. **Load** always works. |

To update later, open **Update** on the status page, pick the file, check the version and tap
**Install**. Your settings stay. The feeder refuses an update during a print.

## When the feeder stops

It beeps three times (not after a restart), shows the reason and pauses a running print. Fix the cause
and tap **Load**.

| Screen | Cause |
| --- | --- |
| `No filament feed` | The printer used 100 mm, but the buffer needed no refill: a clog, or a slipping extruder |
| `Buffer not filling` | Tangled or stuck spool |
| `Buffer not holding` | The buffer empties right after each refill |
| `Extruder not reached` | Loading went 2 m without arriving |
| `Filament not gripped` | The filament did not reach the gear |
| `Buffer stuck`, `Filament not ejected` | Unloading could not finish |
| `Motor fault`, `Motor has no power` | Motor driver error, or no 24 V |
| `Feeder restarted` | The firmware hung or crashed |

## Back to the BIQU firmware

BIQU publishes it in
[bigtreetech/Panda_Bamboo_Feeder](https://github.com/bigtreetech/Panda_Bamboo_Feeder).

**Over Wi-Fi:** take the filament out. Download `panda_bambu_feeder-VERSION.bin` from
[`Firmware`](https://github.com/bigtreetech/Panda_Bamboo_Feeder/tree/master/Firmware) and install it
on Odoshi's **Update** page.

<details>
<summary><b>Over USB</b>, if the feeder no longer starts</summary>

Unplug the 24 V supply, connect the feeder to your computer and write the image from
[`recovery_tool/flash`](https://github.com/bigtreetech/Panda_Bamboo_Feeder/tree/master/recovery_tool/flash)
with [espflash](https://github.com/esp-rs/espflash):

```sh
espflash write-bin 0x0 panda_bamboo_feeder_flash.bin
```

This erases all settings. The Odoshi project has not tested BIQU's recovery image.

</details>

## Good to know

- Odoshi does not link feeders for a second spool, and does not work with BIQU's app or Bambu Lab
  printers' own commands.
- There is no login. Anyone in your network can change settings and install firmware, but cannot move
  filament from the web pages.
- The Wi-Fi password and API key are stored unencrypted. Anyone with the feeder and a USB cable can
  read them.

## Build from source

<details>
<summary>Toolchain, build and test</summary>

You need [bun](https://bun.sh), [espup](https://github.com/esp-rs/espup), `cargo-about` and
[espflash](https://github.com/esp-rs/espflash):

```sh
espup install --targets esp32s3 --toolchain-version 1.100.0.0 --name esp-1.100
. ~/export-esp.sh
cargo install cargo-about --version 0.9.3 --features cli --locked
cargo install espflash --version 4.1.0 --locked
```

Build the web page and license notices first, because the firmware does not compile without them:

```sh
scripts/build-web.sh
cargo fw-build
espflash save-image --chip esp32s3 --flash-size 16mb \
    target/xtensa-esp32s3-none-elf/release/odoshi odoshi.bin
```

`odoshi.bin` is the file for the feeder's update page. `cargo test` runs the tests on your computer.

</details>

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option. Licenses for the bundled software
and font are under **Licenses** on the feeder's status page and in each release's
`THIRD-PARTY-NOTICES.txt`.
