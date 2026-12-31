# Development

`main` has the latest development code. `release` matches the latest public release.

Loop Music Player is a small player you can leave running on Windows x64 or macOS (Apple silicon). It uses Rust, Slint (winit + software renderer) and rodio.

Left-click the rightmost button to cycle through the compact player, playlist and settings. Its icon shows the next view. You can scroll the playlist and search by part of a file name. The list stays open when you pick a track. When the interval ends, the player picks the next track from the whole folder.

1. In Settings, use **Folder** to pick a folder with MP3, WAV or OGG Vorbis files. The player skips subfolders. It shows only the folder name but saves the full path. Click the reload button on the right to pick up added or removed files. This keeps the current track and the play history for this round.
2. Click **Play** to shuffle. The player loops one track until the interval ends, then moves to the next. It shuffles again after a full round. If there is only one track, it keeps looping.
3. Click **Next** to change tracks manually or **Stop** to stop. Changing folders stops playback.
4. Right-click **Next** to keep the current track, or press K while the button has focus. A mark appears on the button, and the track loops past the interval. **Next** and the playlist still change the track, and the new one is kept too. Right-click again to release it, which starts a new interval. Stopping also releases it. The next launch starts without it.

The interval is 1–1440 minutes (default 10). The fade lasts 0–5 seconds in 0.1-second steps (default 3). Set it to 0 for an instant switch. Volume ranges from 0–100% (default 50%). Fade changes take effect on the next track.

Settings are saved in `%LOCALAPPDATA%\LoopMusicPlayer\settings.json` on Windows and `~/Library/Application Support/LoopMusicPlayer/settings.json` on Mac. The app does not import settings from earlier versions’ `localStorage`.

The player streams MP3 and WAV with rodio, and OGG Vorbis with lewton and a bounded read-ahead queue. It uses two sinks only during transitions. Depending on the compression format and audio output setup, you may hear silence at a loop boundary.

**Always on top** is off by default. Turn it on to keep all three views above normal windows. The change takes effect immediately and carries over to the next launch.

**Even volume** plays every track at about -18 LUFS (ITU-R BS.1770) with one fixed gain per track. It never raises a peak above -1 dBFS, overlapping loop tails included. A `REPLAYGAIN_TRACK_GAIN` tag (ID3 TXXX in MP3, Vorbis comment in OGG) takes the place of the measurement. During playback, a low-priority thread measures the next track. A track with `LOOPTAIL=1` is measured as it sounds over ten minutes of looping, since its later passes differ from the first. An unmeasured track waits up to a second before it starts. If that is not enough, it starts as it is and adjusts once measured. This is on for new users and off for settings saved by 2.1.0 or earlier.

The measurements are kept in `loudness.json` next to `settings.json`: a format version, then the path, size, modification time, loudness and peak (linear, before any gain) of each track. A track is measured again when its size or time changes, or when a new version of the player measures differently. You can delete the file at any time. The player drops deleted tracks when it measures another one in the same folder, and keeps at most 5000. Tracks on a disconnected disk stay. Audio files are only read.

Under **Style**, choose Mint (default), Light, Amp, Ivy, Momo or Agari. Changing styles keeps playback going. The player remembers your choice on the next launch.

## Build and test

### macOS (Apple silicon)

Install Xcode Command Line Tools and the arm64 version of stable Rust (1.101 or later). Run these commands from the repository root.

    cargo test --release --locked
    bash scripts/package-macos.sh

The script creates `LoopMusicPlayer.app` and `LoopMusicPlayer_2.1.0_macos_arm64.zip` in `target/release/`. If the build fails on an external drive, run `export CARGO_TARGET_DIR="$HOME/Library/Caches/LoopMusicPlayer/target"` first to change the output directory. The app has an ad hoc signature only and is not notarized.

On first launch, unzip the archive and open `LoopMusicPlayer.app`. If macOS blocks it because it is not notarized, check where you got it, then choose **System Settings → Privacy & Security → Open Anyway**.

### Windows

Install stable Rust for Windows (1.101 or later) and a matching linker. The tested target is `x86_64-pc-windows-gnu`.

    cargo build --release --locked
    cargo test --release --locked
    .\target\release\loop_music_player.exe

The `trim-paths` setting in `Cargo.toml` keeps build machine paths out of the release EXE. Before publishing, run this in PowerShell. The number of occurrences of your username in paths should be 0.

    [regex]::Matches(([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$PWD\target\release\loop_music_player.exe")) -replace '\0'), '[\\/]' + [regex]::Escape($env:USERNAME), 'IgnoreCase').Count

To test audio output, put `short.mp3` and `long.mp3` in `target/tones` and run the following command. **This plays sound.**

    cargo test --release playback_smoke -- --ignored --nocapture

This test checks that playback advances, that the player detects when to switch tracks and that it releases the old sink after the fade. It simulates the switch deadline by adding elapsed time. It also checks keeping a track, changing tracks while keeping, releasing and stopping.

Even volume has two tests that play very quiet tones. The second also needs a folder with at least one MP3, WAV and OGG file each.

    cargo test --release even_volume_playback -- --ignored --nocapture
    cargo test --release measuring_leaves_no_gaps -- --ignored --nocapture

Set `LOUDNESS_TEST_DIR` to that folder. The next test makes no sound. It renders each file with its gain and checks the loudness and peak of the result, over ten minutes for tracks with `LOOPTAIL=1`.

    cargo test --release real_formats -- --ignored --nocapture

## Troubleshooting silence

MP3 playback streams through rodio 0.20’s minimp3 backend. The build also needs a compatible C compiler.

Put the EXE in a writable folder and start it with `--diagnose`. It writes to `playback.log` in the same folder about once a second during playback only. Normal launches do not log anything. The log contains no audio, track names or paths. It resets after it exceeds about 512 KiB.

    .\loop_music_player.exe --diagnose

- `pos_ms` is the time processed by the current sink. It keeps increasing across loops and starts again at zero on a track change.
- `peak` is the current track’s peak absolute sample value before volume adjustment (0–32768). If `peak=0` persists while `advanced=true`, the decoded audio is silent.
- `gain` and `old_gain` are the volume multipliers for the current and previous tracks. The log cannot tell whether the output device is muted or whether the speakers produce sound.
- Repeated `advanced=false` entries mean the playback position is stuck. `empty=true` means the playback queue is empty.

To check the decoder with a local file, set `LOOP_TEST_FILE` to a file at least 1 second long that contains some audible sound. The following test compares every sample from a single decode with each of two loop passes. It makes no sound and leaves the file unchanged.

    cargo test --release --locked decode_two_passes -- --ignored --nocapture

## OGG Vorbis loop regions

The player supports single-stream `.ogg` files. In the Vorbis comments, `LOOPSTART` is a zero-based sample position per channel and `LOOPLENGTH` is the length in samples per channel. Their sum is the exclusive end. The first pass plays from the beginning up to that end. Later passes play only the loop region.

The start defaults to 0. Without a length, the region runs to the end of the track. The whole track loops if the region tags are absent, a number is invalid, the region is out of range or repeated values for the same region tag disagree.

With `LOOPTAIL=1`, the next pass starts at the loop end. The player adds the rest of the previous pass, from that point to the end of the file, at unity gain. A value of 0 or no tag gives a normal loop. The tail follows the same volume, stop and track fade controls as the main audio. The player clamps the sum to the 16-bit range. For very long tails, it keeps up to 16 tail decoders at once, releasing the oldest first.

Set `LOOP_TEST_DIR` to a folder containing `.ogg` files. This test compares every sample in the first pass and the next two loops with the results of sequential decoding.

    cargo test --release --locked compare_loops -- --ignored --nocapture
