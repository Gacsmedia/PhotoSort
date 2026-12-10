# PhotoSort

A Windows tray app, written in Rust, that imports photos and videos from camera SD cards into dated project folders, with brand-numbered file names, previews and video playback.

Insert a card and PhotoSort opens with every shot on it, grouped by shoot day. Name the project, pick a brand, and it copies everything into your library:

```
D:\Photos\2026\12.05.2026 Wedding\PHOTOS\Acme-P-0001.ARW
D:\Photos\2026\12.05.2026 Wedding\VIDEOS\Acme-V-0001.MP4
```

PhotoSort is written in Rust, so it starts fast and uses very little memory, even with hundreds of RAW files on a card.

## Memory use

Measured on Windows 11 as Task Manager shows it (private working set), with a Sony card of 540 files (94 GB):

| What PhotoSort is doing | Memory |
| --- | --- |
| Waiting in the tray for a card | 1.5 MB |
| Import window open, 540 files listed | 51 MB |
| Stepping through photos and videos | 56 MB on average, 85 MB at most |
| Importing 66 files (5.5 GB), copying and verifying | 54 to 63 MB |

Videos play in [mpv](https://mpv.io), a separate program that PhotoSort starts with the window and closes with it. Playing 4K 10-bit video, mpv uses another 140 to 530 MB.

## Features

- Opens by itself when a camera card is inserted (or any SD card / USB drive, if you choose)
- Groups shots by day; a party that runs past midnight stays on the day it started
- Multi-day shoots and shoots spread over several cards, with short folder dates like `01.06-07.2026`
- Numbers carry on after the highest number already in the folder
- Year folders: an existing `2026` (or `2026 Photos`) folder is used, a missing one is created
- Subfolders you build yourself: photos / videos, day, file format, year, month, brand, project or your own text
- Previews of Sony ARW and JPG files, and video playback (10-bit 4:2:2 too) through mpv
- Finds files you imported before, even if they were renamed, and leaves them unticked
- Every copy is checked against the original before it counts as done
- A progress window with thumbnails of what was just copied
- Cancel pauses the import: stop, stop and delete what was copied, or continue
- The card is only ever read, never changed

## Install

Download `PhotoSort-Setup-0.1.0.exe` from [Releases](https://github.com/Gacsmedia/PhotoSort/releases/latest) and run it. Windows may warn that the program is from an unknown publisher, because it isn't code-signed: choose More info, then Run anyway. It installs for your Windows account only, so no administrator rights are needed. Remove it from Settings > Apps.

## Build

Needs Rust and a 64-bit Windows build of [mpv](https://mpv.io) (`mpv.exe` and `d3dcompiler_43.dll`) in `dist\mpv`.

```powershell
.\build-installer.ps1
```

This builds `dist\photosort.exe` and the setup program `dist\PhotoSort-Setup-<version>.exe`, which carries PhotoSort and mpv.

Run `cargo test` for the tests.

## License

PhotoSort is under the [MIT license](LICENSE). mpv is a separate program under the GPL; see [installer/mpv-license.txt](installer/mpv-license.txt).
