<img src="assets/logo.svg" width="96" alt="">

# Soundflux

Hear the same sound on several Windows outputs at once: wired and Bluetooth headphones, speakers, a monitor.

- **Switch outputs on and off.** Whatever your main output plays is copied to the others.
- **Volume per device.** These are the devices' own Windows volumes, so both places always agree.
- **Latency per Bluetooth device.** Bluetooth plays late. Set how late, and the other outputs wait for it.
- **Sound enhancements per device.** Bass and treble for every output Soundflux feeds. The main output is played by Windows itself, so its enhancements are in the Windows sound settings.

[**Download the latest version**](https://github.com/Hackmaass/Soundflux/releases/latest): one file, nothing to install. It is not signed, so Windows may ask before the first run.

## Getting two outputs in sync

1. Make the Bluetooth device the main output. Windows usually does this when it connects; otherwise use **Make main**.
2. Switch on the other output.
3. Move the Bluetooth device's **Latency** until the two match. Most need 150 to 300 ms.

Soundflux can only delay an output, never speed one up. That is why the slowest device should be the main one.

Closing the window leaves Soundflux playing in the notification area, next to the clock. Click the icon to open it, right-click it to quit. The cog has settings for this and for starting with Windows. Settings are in `%APPDATA%\Soundflux\settings.json`.

## Build

Needs Windows 10 or 11 and Rust, with one of these:

- `x86_64-pc-windows-msvc` and the Visual Studio C++ build tools
- `x86_64-pc-windows-gnullvm` with [LLVM-MinGW](https://github.com/mstorsjo/llvm-mingw) on `PATH`. Without the Windows SDK, run `scripts/shaders.py` once first; it explains itself.

```sh
cargo build --release   # target/release/soundflux.exe
cargo test
```

## Release

Set the version in `Cargo.toml`, commit, then push a tag with the same version. GitHub tests, builds and publishes it.

```sh
git tag v0.2.0
git push origin v0.2.0
```

## Code

| File | What it does |
| --- | --- |
| `src/sync.rs` | Decides what each output plays next, and hides Bluetooth stalls and clock drift |
| `src/engine.rs` | Captures the main output and feeds the others (WASAPI) |
| `src/tone.rs` | Bass and treble |
| `src/devices.rs` | Lists devices, sets volume and the main output |
| `src/tray.rs`, `src/startup.rs` | Notification area icon, starting with Windows |
| `src/mixer.rs` | The window, built with [GPUI Kit](https://github.com/longbridge/gpui-kit) |
