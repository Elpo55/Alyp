# Alyp

![Alyp dashboard showing Colt at 842 of 1,000 trophies and four brawlers queued for Brawl Ball](assets/dashboard.png)

Alyp plays Brawl Stars on an Android phone or emulator. Pick your brawlers, set a target for each one, and start the queue from your computer.

## Download

[Windows x64](https://github.com/sonREvenge/Alyp/releases/latest/download/Alyp-windows-x64.zip) · [Mac with Apple silicon](https://github.com/sonREvenge/Alyp/releases/latest/download/Alyp-macos-arm64.zip) · [Mac with Intel](https://github.com/sonREvenge/Alyp/releases/latest/download/Alyp-macos-x86_64.zip)

On Windows, extract the whole ZIP to a new folder and run `Alyp.exe`. Keep the files together. If Windows asks for [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/), install the Evergreen Runtime. On macOS 15 or later, move `Alyp.app` to Applications. All downloads include ADB and the vision models.

Switching from the Electron app? Your profiles and match history carry over. Enter your API key and bot tokens once in the new app. For portable installs, keep `Alyp-data` next to `Alyp.exe` or `Alyp.app`.

## First session

1. Connect your phone by USB with USB debugging enabled, or turn on ADB in your emulator. Accept the debugging prompt if it appears.
2. Open Brawl Stars in landscape and choose an event.
3. In **Brawlers**, add a brawler and set a goal. To reach 1,000 trophies, enter `1000` under **Trophies** and leave **Matches** and **Wins** at `0`.
4. On the **Dashboard**, select your device and click **Start**.

To check capture speed and model latency, select your device and open **Debug → Run benchmark** before starting a session. If your emulator slows down, choose **Power saver** in **Settings → Device & performance** and click **Save**.

In **Playstyles**, choose a default for the queue. Load your roster with your player tag and Brawl Stars API key to give individual brawlers their own styles. Choose **Default** again to make a brawler follow the queue setting.

## Build from source

Install Rust with rustup, Node.js 24 and CMake. On Windows, use the Visual Studio C++ build tools and MSYS2 with `mingw-w64-ucrt-x86_64-gcc` and `mingw-w64-ucrt-x86_64-zlib`. On macOS, use Xcode Command Line Tools and NASM.

```sh
npm ci --prefix desktop
cargo xtask dev
```

The first build downloads the native libraries and compiles FFmpeg. Run `cargo xtask test` to check the app. `cargo xtask package` builds and verifies a ZIP in `dist/` for the current system. On Mac, use a native terminal for your Mac’s architecture.

## Credits

Vision models by [AngelFireLA](https://github.com/AngelFireLA/BrawlStarsBotMaking). Brawler portraits and menu images from [PylaAI](https://github.com/PylaAI/PylaAI). Desktop UI adapted from [T3 Code](https://github.com/pingdotgg/t3code).
