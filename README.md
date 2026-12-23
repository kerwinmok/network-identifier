# wifi-identifier

A small Wi-Fi analyzer that ranks nearby networks and inspects the active connection in real time. It is a single Rust binary of about 0.7 MB that uses about 9 MB of RAM on Windows 11, with no web framework or bundled browser.

## Download

**[Download wifi-identifier.exe](https://github.com/kerwinmok/network-identifier/releases/latest/download/wifi-identifier.exe)** for 64-bit Windows 10 or 11, then double-click it. There is nothing to install.

The file is not code-signed, so Windows may show "Windows protected your PC". Choose **More info**, then **Run anyway**. Checksums and notes are on the [releases page](https://github.com/kerwinmok/network-identifier/releases).

<!-- Screenshot placeholder: save an image as docs/screenshot.png and link it here.
     Blur SSIDs and BSSIDs first, because they can reveal where you live. -->

## What it shows

- **Four highlights:** the closest access point, the strongest bandwidth, the best expected network, and the active connection.
- **Network table:** one row per SSID that expands to each access point, with search, band filter and sorting. It covers signal, channel, width, Wi-Fi generation, MIMO, PHY rate, congestion, BSS load, security, vendor and a 0–100 score. Hover over a score to see how it was built.
- **Channel chart:** every radio drawn across 2.4, 5 and 6 GHz, with a suggested channel per band.
- **Radar:** access points placed by estimated distance from you. A Wi-Fi adapter cannot sense direction, so only the distance means something.
- **Plain-word help:** hover over any `?` to see what a value means and whether higher or lower is better.
- **Adapter panel:** driver, IP details, signal history, ping, jitter and loss to the gateway and 1.1.1.1, and an on-demand speed test.
- **Export:** JSON, CSV or a copied row.

Values an access point does not advertise appear as `—`. Nothing is filled in by guessing.

## Build from source

You need [Rust](https://rustup.rs) 1.88 or newer.

```
cargo build --release
```

The result is `target/release/wifi-identifier` (`.exe` on Windows), which you can copy anywhere.

**Windows:** run `wifi-identifier.exe`. It opens a compact window and quits when you close it. If you use the `x86_64-pc-windows-gnu` toolchain, build from PowerShell with MinGW-w64 on your `PATH`.

**Linux:** install `iw`, and optionally NetworkManager for `nmcli`. Starting a scan needs root, so without `sudo` the app asks NetworkManager to scan and reads the cached results.

### Terminal use

```
wifi-identifier --cli                 # one table
wifi-identifier --watch --interval 10 # refresh in place
wifi-identifier --json                # one JSON document
wifi-identifier --watch --json        # one JSON object per line
wifi-identifier --speedtest
```

`--help` lists every option.

### "Windows is hiding Wi-Fi details"

Windows 11 24H2 and later treat Wi-Fi scan results as location data. Turn on **Location services** and **Let desktop apps access your location**. The button in the app, or `wifi-identifier --location-settings`, opens the right page.

## Reading the numbers

- **Est. distance** is free-space path loss solved for distance, assuming 0 dBm effective transmit power (about 20 dBm sent, minus typical indoor and antenna losses). Walls weaken the signal and make an access point look farther away than it is. Use it to compare, not to measure.
- **Max PHY** is the theoretical ceiling of the radio link. Real throughput is always lower.
- **Est. rate** is a rough one-device throughput. It takes the fastest modulation the signal supports, caps it at two antennas, then allows for protocol overhead and channel load.
- **Measured speed** exists only for this PC's own connection. The test uses `speed.cloudflare.com` and up to 140 MB. If the traffic left through Ethernet or a VPN, the app says so.
- **Co / overlap** counts physical radios, so several SSIDs from one access point count once.
- A `~` marks a value derived from something else, such as a vendor read from a virtual MAC or dBm converted from a percentage.

### Score

| Part | Points | Full marks |
|---|---|---|
| Signal | 35 | −50 dBm or better |
| Channel width | 15 | 320 MHz |
| PHY rate | 15 | 5.8 Gbps (log scale) |
| Clear channel | 15 | no airtime in use |
| Band | 10 | 6 GHz |
| Security | 10 | WPA3 or Enterprise |

Unknown parts are left out and the rest is scaled up. Below −75 dBm the total is reduced, because a weak link cannot use the access point's best features. Wi-Fi Direct devices such as printers are listed but never picked as a highlight.

## Limits

- The Windows backend reads raw 802.11 elements through the Native Wi-Fi API. If that is unavailable it falls back to `netsh`, which has no width, MIMO or exact dBm, and which is parsed in English only.
- The Linux backend is tested against sample `iw` and `nmcli` output, not yet on real hardware.
- 6 GHz and Wi-Fi 7 networks appear only if your adapter supports them.
- Scanning briefly takes the radio off its channel. Pause auto-refresh while gaming or on a call.

## Privacy

The dashboard listens on `127.0.0.1` only and rejects requests from other websites. Scan results never leave your PC. The only outside traffic is ping to 1.1.1.1 while you are connected to Wi-Fi with the dashboard open, and the speed test when you start it.

## Code layout

```
src/main.rs, args.rs, cli.rs   entry point and terminal output
src/snapshot.rs                one scan result, shared by every output
src/wifi/                      scanner interface, IE parser, PHY rates, scoring, vendor lookup
src/wifi/windows/, linux/      platform backends
src/speedtest/                 ping, latency stats, throughput test
src/ui/                        local server and embedded dashboard
```

Run the tests with `cargo test`. Vendor prefixes in `src/wifi/oui.txt` come from the IEEE registry.

## License

[MIT](LICENSE)
