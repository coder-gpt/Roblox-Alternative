<img src="readme/rust.png" alt="Rust" width="120">

# Roblox Alternative

A small 3D Android game built with **Rust** and the **Bevy** engine. Enter a Roblox username, see that player's avatar, and run around a baseplate under a blue sky using an on-screen joystick and jump button.

> Not affiliated with, endorsed by, or sponsored by Roblox Corporation.

## Features

- Username entry screen with a built-in on-screen keyboard
- Roblox avatar loaded from Roblox's public APIs (no password or login needed)
- Flat grey baseplate with a grid texture, plus a spawn pad
- Gradient sky dome that follows the camera
- Floating joystick on the left half of the screen
- Jump button at the bottom right
- Drag on the right half of the screen to turn the camera

## Controls

| Action | Touch | Desktop (testing) |
| --- | --- | --- |
| Move | Touch and drag on the left side | `W` `A` `S` `D` |
| Look around | Drag on the right side | Hold right mouse button and drag |
| Jump | Jump button | `Space` |

## Project structure

```
Roblox-Alternative/
├── .github/
│   └── workflows/
│       └── android.yml
├── readme/
│   └── rust.png
├── src/
│   └── lib.rs
├── .gitignore
├── Cargo.toml
└── README.md
```

## Building the APK (GitHub Actions)

The APK is built on GitHub, so nothing needs to be installed locally.

1. Add the signing secrets once: **Settings → Secrets and variables → Actions**
   - `KEYSTORE_BASE64`: your release keystore, base64-encoded
   - `KEYSTORE_PASSWORD`: the keystore password
2. Go to the **Actions** tab, choose **Build Android APK**, and tap **Run workflow**.
3. When the run is green, download the **blockworld-apk** artifact, unzip it, and install the `.apk`.

Builds only run when started manually. Every build is signed with the same key, so new versions install over the old one.

Keep a backup of your keystore. If it is lost, existing installs can no longer be updated.

## Tech

- [Rust](https://www.rust-lang.org/)
- [Bevy 0.16](https://bevyengine.org/)
- [reqwest](https://crates.io/crates/reqwest) for the Roblox API requests
- [cargo-apk](https://crates.io/crates/cargo-apk) to package the Android build

## Limitations

- The username screen is **not a real sign-in**. Anyone can type any username and see that player's public avatar.
- The avatar is a flat 2D image for now; a 3D avatar model is not implemented yet.
- The username is not saved between launches.
- Currently builds for 64-bit ARM Android only (`aarch64`).
