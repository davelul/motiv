# Motiv

Living wallpapers for Windows 10 (1809 or later) and Windows 11: video, GIF, and motifs drawn live by your graphics card. Written in Rust, one exe file, nothing to install.

**[Download Motiv 0.7.3](https://github.com/nullquack/motiv/raw/main/last-ned/Motiv.zip)**: unpack the zip file and start `Motiv.exe`. The program is not signed, so Windows may show a warning the first time.

## Using it

Start `Motiv.exe`, then pick a motif or drop your own files into the window. The wallpaper keeps playing when you close the window. The icon sits in the notification area: it glows while something plays and goes dark when paused.

- **The guide:** the first time, Motiv shows four short steps: language, wallpaper, how it works, and a home on your PC. You can skip it, and see it again under System.
- **In the Start menu:** Motiv can put a copy of itself in `%LOCALAPPDATA%\Programs\Motiv` with a shortcut in the Start menu. Then you can delete what you downloaded. Turn it on and off under System.
- **Updating:** start the new `Motiv.exe`. The old one quits by itself, and the copy in the Start menu is updated.
- **Language:** Norwegian or English, under System. The first time, it follows Windows.
- **Built-in motifs:** Frames, Evening sea, Morning in the forest, Rain over the city, The cabin, Embers and Northern lights. They are drawn as you watch, so they don't repeat like a video. You can change speed, colours and frame rate. If you remove any, you can put them back under System.
- **Weather:** turn it on under Weather and choose your place. Rain, snow, sleet, fog and thunder then appear on the wallpaper when they are forecast where you live. It goes on top of everything, still pictures too. To keep it off one wallpaper, turn off “Show the weather here” to the right in the library. “Rain over the city” has its own weather and gets no more.
- **Transitions:** wallpapers fade into each other when they change. Turn it off under Playback.
- **Loops:** the end of a video glides into the start. Motiv first checks whether the video already loops by itself, and then leaves it alone. Turn it off per video with “Smooth loop”.
- **Screen saver:** choose how long the PC should sit untouched, and whether to show your wallpaper or the motifs in turn. It waits while you watch films, play games or present in full screen. It does not lock the PC.
- **Large window:** in a large window everything grows a little, and the pages show your wallpaper live beside the settings.
- **Menu sounds and movement:** both can be turned off under System. If animations are off in Windows, the menus stay still anyway.
- **Formats:** GIF, ordinary pictures, and any video Windows has a codec for (H.264 always; HEVC, VP9 and AV1 may need an extension from the Microsoft Store). Sound is not played.
- **Explore:** search for wallpapers inside the program, with 1080p, 1440p and 4K options. Click a result to see it large before you download. The arrows (or arrow keys) browse, Enter downloads, Esc goes back. The arrow at the top of a tile downloads right away.
  - Video previews are a light version. The download has the resolution shown below it.
  - *Pixabay* has video. Everyone needs their own free key, and Motiv guides you the first time.
  - *Wallhaven* has still pictures only and needs no key.
- **YouTube clips:** choose “YouTube: clips” in Explore and paste a link. Drag the two yellow handles, then press “Clip and use”. Only that part is fetched, without sound, and it goes straight into the library and onto the screen you chose.
  - The first time, Motiv gets three free tools from GitHub: yt-dlp, ffmpeg and Deno. That's about 140 MB to download and 350 MB on the disk. Remove them again under System.
  - Drag the middle of the clip to move it, or click the narrow strip below to jump. The arrows and arrow keys move one frame at a time. Space plays and pauses. Esc closes the video.
  - For videos over an hour, the first hour is shown.
  - YouTube's terms usually don't allow downloading without consent. Use it for your own videos and others you're allowed to save.
- **Choosing a screen:** with more than one screen, click one of them at the lower left in Explore. The button says where the wallpaper will go. If the screens show the same thing, the choice applies to that one only, and the others keep theirs. Click it again to go back to all.
- **Removing a wallpaper:** the bin on the tile, or the button at the top right. “Delete” also removes the file Motiv downloaded; “Remove” only takes your own files and the motifs off the list.
- **Boosted frame rate:** choose 60, 120 or Screen under “Boost frame rate”. Motiv follows the movement and works out pictures in between, locked to the screen's refresh. On a 144 Hz screen, 60 therefore becomes 72. It uses more of the graphics card, and small, fast things (snow, sparks) may flicker a little.
- **Back and forward:** the side buttons on the mouse, or Alt + left and right arrow, work as in a browser.
- **Keyboard:** Tab, arrow keys, space, Esc.
- **Command line:** `Motiv.exe --tray` starts hidden. `Motiv.exe file.mp4` adds a file.
- **Downloaded wallpapers:** `%LOCALAPPDATA%\Motiv\bibliotek`, or System → Downloaded wallpapers → Open folder. Your own files stay where you keep them; if you move them, Motiv can no longer find them.
- **Settings and log:** `%APPDATA%\Motiv`

## If something doesn't work

- **The wallpaper stutters on a fast PC:** the bottom of the System page says which graphics card Motiv draws on. If it's the wrong one, the screen is probably plugged into the motherboard instead of the graphics card. The log tells how evenly the frames came (the lines with “takt”).
- **The YouTube video won't open:** try again in a while. Motiv looks for a new yt-dlp once a day, and when something fails.
- **Black desktop:** turn on System → Compatible drawing.
- **The desktop is slow or stutters with G-Sync:** turn on Playback → Keep G-Sync away from the wallpaper, and restart Motiv. It saves one setting in the NVIDIA driver that only applies to Motiv.exe, so G-Sync in games is unchanged. Windows asks for permission because the driver requires an administrator. Turning it off removes the setting again. If you move Motiv.exe, turn it on again.
- **Video stutters:** turn off Playback → Processor saving mode. The text below the file name says whether video is decoded on the GPU or CPU.
- **The motifs or the weather use too much of the graphics card:** set Playback → Resolution to 75% or 50%.
- **Two screen savers:** if you already have one in Windows, the one with the shortest wait starts. Turn one of them off.
- **Removing the program:** turn off “Start with Windows” and “In the Start menu”, quit, and delete the exe file, `%APPDATA%\Motiv`, `%LOCALAPPDATA%\Programs\Motiv` and `%LOCALAPPDATA%\Motiv` (downloads and cache, including previews, up to 400 MB).

## Network and privacy

- Motiv only uses the network while Explore is open, something is downloading, or the weather is on. It only talks to pixabay.com, wallhaven.cc and open-meteo.com, and to YouTube and GitHub when you use YouTube clips.
- Weather: Motiv sends the place you chose, rounded to about a kilometre, every 20 minutes while someone can see the screen. It does not look for where you are.
- In Norway and Sweden the forecast builds on the Norwegian Meteorological Institute's own model. Fog and thunder come from the German weather service.
- Weather data comes from [Open-Meteo.com](https://open-meteo.com/) under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Motiv turns it into effects. The service is free for non-commercial use.
- The Pixabay key is stored encrypted for your Windows user. It is not included when you share the program, and is never written to the log.
- The clipboard is read only while the guide is waiting for the key.
- Pictures and videos belong to the people who made them. Share the program, not the downloads.

The wordmark is drawn after Bricolage Grotesque (SIL Open Font License).
