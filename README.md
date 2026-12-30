<p align="center"><strong>English</strong> | <a href="README.es.md">Español</a></p>

![Your music, on the taskbar: the Aux Universal panel open above its player on the Windows taskbar](docs/images/hero.png)

<h1 align="center">Aux Universal</h1>

<p align="center"><strong>The music player widget Windows 11 forgot to put on the taskbar.</strong><br>
Works with Spotify, your browser and any app in Windows' media controls.</p>

<p align="center">
  <a href="https://github.com/brunooyb/Aux-Universal/releases/latest"><img src="https://img.shields.io/github/v/release/brunooyb/Aux-Universal?color=8a3fb0&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Windows-11-8a3fb0" alt="Windows 11">
  <img src="https://img.shields.io/badge/built_with-Rust-8a3fb0" alt="Built with Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-8a3fb0" alt="MIT license"></a>
</p>

<h3 align="center"><a href="https://github.com/brunooyb/Aux-Universal/releases/latest/download/Aux-Universal.exe">⬇ Download for Windows 11</a></h3>
<p align="center">0.7 MB · one file · nothing to install · free</p>

## Why you'll like it

- 🎵 **Every player in one place.** See what's open and pick which one to control with a click.
- 🔀 **Shuffle and repeat almost everywhere,** even in some apps that don't offer them to Windows.
- 🖤 **True black theme,** plus light, dark and see-through glass that takes the color of the cover.
- 🪶 **Tiny.** 0.7 MB on disk, about 12 MB of memory and 0% CPU at rest.
- 🔒 **Private.** No account, no tracking, no internet connection at all.
- 🌎 **English and Spanish,** chosen from your Windows settings.

![Make it yours: the panel in black, glass and light](docs/images/themes.webp)

![One panel, every player: the list of open players](docs/images/players.png)

## Get started

1. **[Download Aux-Universal.exe](https://github.com/brunooyb/Aux-Universal/releases/latest/download/Aux-Universal.exe)** and keep it wherever you like.
2. Open it. It isn't signed, so Windows may say **Windows protected your PC**: click **More info**, then **Run anyway**.
   The file's SHA-256 is in the [release](https://github.com/brunooyb/Aux-Universal/releases/latest).
3. Play something. The player shows up on your taskbar; click it to open the panel.

Right-click the player to quit. Themes, colors and **Start with Windows** are in the panel's settings.

If it earns a spot on your taskbar, a ⭐ helps other people find it.

## What works where

| Player | Shuffle | Repeat |
|---|---|---|
| Spotify | Yes | Yes |
| Spotifast | Yes | Yes, once something has played |
| BitChord portable | Mixes the queue once; it has no on or off | Yes; a change made in BitChord can take a while to show |
| Browsers | No | Repeats the song, if the page allows seeking |
| Others | If they offer it to Windows, or have a recognizable button next to previous/next | The same, or repeats the song |

Play, pause, previous, next, seek and volume work wherever the player allows them.

<details>
<summary><strong>Is this the same as Aux?</strong></summary>

It's an unofficial fork of **[Aux](https://github.com/ahizechi/Aux)** by [ahizechi](https://github.com/ahizechi), who
made the design and most of the interface. Aux plays your Spotify Premium playlists and has search. Aux Universal
controls any player instead, and has no sign-in, playlists, search, installer or automatic updates. If you only use
Spotify, try the original.
</details>

<details>
<summary><strong>What does it read and store?</strong></summary>

It reads what players share with Windows. While the panel is open it also looks for the shuffle and repeat buttons in
the player's window, never in browsers, and reads BitChord's repeat mode from its settings file. With **Glass** on, it
takes a picture of the desktop when the panel opens, kept only in memory. Its settings live in the registry.
</details>

<details>
<summary><strong>The time is wrong with BitChord</strong></summary>

BitChord doesn't say how far into the song it is, so the time can be off if you open Aux Universal mid-song or seek from
BitChord. It is right again with the next song.
</details>

<details>
<summary><strong>How do I remove it?</strong></summary>

1. In settings, untick **Start with Windows** and click **Quit**.
2. Delete the `.exe`, and the `%LOCALAPPDATA%\AuxUniversal` folder if there is one (it only holds crash notes).
3. Delete the key `HKEY_CURRENT_USER\Software\AuxUniversal` with `regedit`.
</details>

<details>
<summary><strong>Build it yourself</strong></summary>

You need [Rust](https://rustup.rs) (MSVC) and Visual Studio Build Tools with **Desktop development with C++**. In
PowerShell, from the `app` folder:

```powershell
. .\scripts\env.ps1
Invoke-ReleaseBuild
```

The program ends up in `app\target\release\aux-universal.exe`. The numbers above come from `app\scripts\measure.ps1`.
</details>

## Contributing

Found a player that misbehaves? [Open an issue](https://github.com/brunooyb/Aux-Universal/issues) with its name and what
happened. Pull requests are welcome.

Also by me: **[TrueBlack](https://github.com/brunooyb/TrueBlack)**, real black dark mode for every website.

[MIT license](LICENSE), the same as Aux. The [Geist](https://vercel.com/font) font uses the
[SIL Open Font License](app/assets/Geist-OFL.txt).
