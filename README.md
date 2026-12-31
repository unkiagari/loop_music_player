# Loop Music Player

![Loop Music Player in Mint, Light, Amp, Ivy, Momo and Agari](docs/images/styles.png)

This music player randomly switches looping music at regular intervals with a crossfade.

It was created for my live streaming and work.

[Download for Windows x64 or Mac (Apple silicon)](https://github.com/unkiagari/loop_music_player/releases/latest)

On a Mac, unzip the file and open the app. If macOS blocks it, check the source first, then go to **System Settings → Privacy & Security → Open Anyway**.

1. Click **Folder** and pick a folder with MP3, WAV or OGG Vorbis files.
2. Set **Interval** and **Crossfade**, then press Play.
3. Use the rightmost button to switch between [the player, playlist and settings](docs/images/agari.png).
4. Right-click **Next** to stay on a track you like. Right-click again to move on.
5. Turn on **Even volume** to play loud and quiet tracks at about the same level.

For OGG Vorbis at 44.1 kHz, try `LOOPSTART=44100` and `LOOPLENGTH=88200`. The first second plays once, then the next two seconds loop. Add `LOOPTAIL=1` to let the ending ring out over the next loop.

Use trusted files. It’s unclear if the reported double-free bug in `slice-ring-buffer` affects this app.

[Build, test and troubleshoot](docs/development.md)

^v^
