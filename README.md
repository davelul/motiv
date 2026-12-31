# Motiv

Levende bakgrunner på Windows 10 (1809 eller nyere) og Windows 11: video, GIF og motiver som skjermkortet tegner selv. Skrevet i Rust, én exe-fil, ingen installasjon. *In English: [README.en.md](README.en.md).*

Motiv het Nordlys til og med versjon 0.4. Første gang du starter Motiv, tar det over innstillinger, bibliotek, nedlastinger, Pixabay-nøkkel og oppstart med Windows. Den gamle `Nordlys.exe` kan du slette.

**[Last ned Motiv 0.7.3](https://github.com/nullquack/motiv/raw/main/last-ned/Motiv.zip)**: pakk ut zip-filen og start `Motiv.exe`. Programmet er ikke signert, så Windows kan vise en advarsel første gang.

## Bruk

Start `Motiv.exe`, og velg et motiv eller slipp dine egne filer inn i vinduet. Lukker du vinduet, fortsetter bakgrunnen. Ikonet ligger i systemstatusfeltet: det lyser når noe spiller, og er mørkt på pause.

- **Guiden:** første gang viser Motiv fire korte steg: språk, bakgrunn, slik virker det, og fast plass på PC-en. Du kan hoppe over, og se den igjen under System.
- **I Start-menyen:** Motiv kan legge en kopi av seg selv i `%LOCALAPPDATA%\Programs\Motiv` med snarvei i Start-menyen. Da kan du slette det du lastet ned. Slås av og på under System.
- **Oppdatere:** start den nye `Motiv.exe`. Den gamle avslutter seg selv, og kopien i Start-menyen blir oppdatert.
- **Språk:** norsk eller engelsk under System. Første gang følger det Windows.
- **Innebygde motiver:** Rammer, Kveldshav, Morgen i skogen, Regn over byen, Hytta, Glør og Nordlys. De tegnes mens du ser på, så de gjentar seg ikke som en video. Du kan endre fart, farger og bildefrekvens. Har du fjernet noen, får du dem tilbake under System.
- **Vær:** slå på under Vær og velg stedet ditt. Da kommer regn, snø, sludd, tåke og torden på bakgrunnen når det er meldt der du bor. Det legges oppå alt, også stillbilder. Vil du slippe det på én bakgrunn, slår du av «Vis været her» til høyre i biblioteket. «Regn over byen» har sitt eget vær og får ikke mer.
- **Overganger:** bakgrunnene toner over i hverandre når de byttes. Slå av under Avspilling.
- **Løkker:** slutten av en video glir over i starten. Motiv sjekker først om videoen allerede går rundt av seg selv, og lar den da være i fred. Slå av per video med «Myk overgang i løkken».
- **Skjermsparer:** velg hvor lenge PC-en skal stå urørt, og om du vil se bakgrunnen din eller motivene på omgang. Den venter mens du ser film, spiller eller viser noe i fullskjerm. Den låser ikke PC-en.
- **Stort vindu:** er vinduet stort, vokser alt litt, og sidene viser bakgrunnen din levende ved siden av innstillingene.
- **Menylyder og bevegelse:** begge slås av under System. Har du slått av animasjoner i Windows, står menyene stille uansett.
- **Formater:** GIF, vanlige bilder og all video Windows har kodek for (H.264 alltid; HEVC, VP9 og AV1 kan kreve en utvidelse fra Microsoft Store). Lyd spilles ikke.
- **Utforsk:** søk etter bakgrunner i programmet, med valg for 1080p, 1440p og 4K. Klikk på et treff for å se det stort før du laster ned. Pilene (eller piltastene) blar, Enter laster ned, Esc går tilbake. Pilen øverst på flisen laster ned uten å vise først.
  - Forhåndsvisningen av video er en lett utgave. Nedlastingen har den oppløsningen som står under den.
  - *Pixabay* har video. Alle trenger sin egen gratis nøkkel, og Motiv viser veien første gang. Søk på engelsk gir flest treff; norske ord prøves også.
  - *Wallhaven* har kun stillbilder og trenger ingen nøkkel.
- **YouTube-klipp:** velg «YouTube: klipp» i Utforsk og lim inn en lenke. Dra i de to gule håndtakene, og trykk «Klipp og bruk». Bare den delen hentes, uten lyd, og den legges rett i biblioteket og på skjermen du har valgt.
  - Første gang henter Motiv tre gratis verktøy fra GitHub: yt-dlp, ffmpeg og Deno. Det er omtrent 140 MB å laste ned og 350 MB på disken. Fjern dem igjen under System.
  - Dra midt i klippet for å flytte det, eller trykk i den smale stripen under for å hoppe. Pilene og piltastene flytter ett bilde om gangen. Mellomrom spiller og stopper. Esc lukker videoen.
  - Av videoer på over en time vises den første timen.
  - YouTubes vilkår tillater vanligvis ikke nedlasting uten samtykke. Bruk det til egne videoer og annet du har lov til å lagre.
- **Velge skjerm:** har du flere skjermer, klikker du på en av dem nede til venstre i Utforsk. Knappen sier hvor bakgrunnen havner. Viser skjermene det samme, gjelder valget bare den ene, og de andre beholder sitt. Klikk en gang til for å gå tilbake til alle.
- **Fjerne en bakgrunn:** søppelbøtten på flisen, eller knappen øverst til høyre. «Slett» fjerner også filen Motiv har lastet ned; «Fjern» tar bare dine egne filer og motivene ut av listen.
- **Økt bildefrekvens:** velg 60, 120 eller Skjerm under «Øk bildefrekvens». Motiv følger bevegelsen og regner ut bilder imellom, og takten låses til skjermen. På en 144 Hz-skjerm gir 60 derfor 72. Det bruker mer av skjermkortet, og små, raske ting (snø, gnister) kan flimre litt.
- **Tilbake og fram:** sideknappene på musa, eller Alt + venstre og høyre pil, virker som i en nettleser.
- **Tastatur:** Tab, piltaster, mellomrom, Esc.
- **Kommandolinje:** `Motiv.exe --tray` starter skjult. `Motiv.exe fil.mp4` legger til en fil.
- **Nedlastede bakgrunner:** `%LOCALAPPDATA%\Motiv\bibliotek`, eller System → Nedlastede bakgrunner → Åpne mappe. Dine egne filer blir der du har dem; flytter du dem, finner ikke Motiv dem lenger.
- **Innstillinger og logg:** `%APPDATA%\Motiv`

## Hvis noe ikke virker

- **Bakgrunnen hakker på en rask PC:** se nederst under System hvilket skjermkort Motiv tegner på. Er det feil kort, står skjermen trolig i hovedkortet i stedet for skjermkortet. Loggen forteller hvor jevnt bildene kom (linjene med «takt»).
- **YouTube-videoen lar seg ikke åpne:** prøv igjen om litt. Motiv ser etter ny yt-dlp en gang i døgnet, og når noe feiler.
- **Svart skrivebord:** slå på System → Kompatibel tegning.
- **Skrivebordet er tregt eller hakker med G-Sync:** slå på Avspilling → Hold G-Sync unna bakgrunnen, og start Motiv på nytt. Det lagrer én innstilling i NVIDIA-driveren som bare gjelder Motiv.exe, så G-Sync i spill er som før. Windows ber om tillatelse, fordi driveren krever administrator. Slår du den av, blir innstillingen fjernet igjen. Flytter du Motiv.exe, må den slås på på nytt.
- **Videoen hakker:** slå av Avspilling → Sparemodus for prosessoren. Under filnavnet står det om videoen dekodes på GPU eller CPU.
- **Motivene eller været bruker for mye av skjermkortet:** sett Avspilling → Oppløsning til 75 % eller 50 %.
- **To skjermsparere:** har du allerede en i Windows, starter den som har kortest ventetid. Slå av den ene.
- **Fjerne programmet:** slå av «Start med Windows» og «I Start-menyen», avslutt, og slett exe-filen, `%APPDATA%\Motiv`, `%LOCALAPPDATA%\Programs\Motiv` og `%LOCALAPPDATA%\Motiv` (nedlastinger og hurtiglager, inkludert forhåndsvisninger, opptil 400 MB).

## Nett og personvern

- Motiv bruker bare nettet når Utforsk er åpen, noe lastes ned, eller været er slått på. Det snakker bare med pixabay.com, wallhaven.cc og open-meteo.com, og med YouTube og GitHub når du bruker YouTube-klipp.
- Været: Motiv sender stedet du har valgt, avrundet til omtrent en kilometer, hvert 20. minutt mens noen kan se skjermen. Det leter ikke etter hvor du er.
- I Norge og Sverige bygger meldingen på modellen til Meteorologisk institutt, som også står bak Yr. Tåke og torden kommer fra den tyske værtjenesten.
- Værdata kommer fra [Open-Meteo.com](https://open-meteo.com/) med lisensen [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Motiv gjør dem om til effekter. Tjenesten er gratis så lenge bruken ikke er kommersiell.
- Pixabay-nøkkelen lagres kryptert for din Windows-bruker. Den følger ikke med når du deler programmet, og skrives aldri i loggen.
- Utklippstavlen leses kun mens veiviseren venter på nøkkelen.
- Søkesvar gjenbrukes i 24 timer, slik Pixabay krever.
- Bildene og videoene tilhører dem som laget dem. Del programmet, ikke nedlastingene.

## Hvorfor det er lett

- Video dekodes i skjermkortets videodel og blir der. Lydsporet røres ikke.
- GIF-er som får plass i videominnet, dekodes bare én gang.
- Samme fil på flere skjermer dekodes én gang.
- Det tegnes aldri flere piksler enn kilden har; Windows skalerer opp resten.
- Motivene tegnes 30 ganger i sekundet og i høyst 1920 × 1200 piksler. Uten skjermkort tegnes de mye grovere.
- Lysstyrke, kontrast og metning er én matrise, så de er gratis.
- Været er ett ekstra lag i høyst 1920 × 1200 piksler. Det følger bildene i videoen, eller tegnes 30 ganger i sekundet over et stillbilde.
- Den andre dekoderen i en løkke finnes bare rundt overgangen. Videoer under 25 sekunder beholder den, så filen slipper å åpnes hele tiden.
- Mellom bildene sover programmet. I pause frigjøres dekoder og teksturer etter 12 sekunder.
- Grensesnittet og Media Foundation lastes først når de trengs.

## Bygge selv

Installer Rust fra https://rustup.rs, og kjør:

```
cargo build --release
cargo test
```

Filen havner i `target\release\Motiv.exe`. `--features split-screen` later som om skjermen er to, for testing. `--features selftest` måler mellombilder mot en fasit, tegner motivene til fil og logger bildetakten.

| Fil | Ansvar |
|---|---|
| `main.rs` | Vinduer, systemstatusfelt, hendelser |
| `engine.rs` | Avspillingstråden: timing, pause, tegning |
| `scenes.rs`, `scenes.hlsl` | De innebygde motivene |
| `weather.rs`, `forecast.rs` | Værmeldingen: tolkning (testet) og henting |
| `sky.rs` | Været som lag oppå bakgrunnen |
| `seam.rs` | Overgangen mellom rundene i en video |
| `sound.rs` | Menylydene, laget i programmet (testet) |
| `video.rs`, `gifs.rs`, `still.rs` | Lesing av hver filtype |
| `gpu.rs`, `shader.hlsl`, `color.rs` | Direct3D 11 og farger |
| `flow.rs`, `flow.hlsl`, `between.hlsl` | Bevegelsen mellom to bilder, og bildene imellom |
| `pace.rs` | Takt etter skjermens oppdatering (testet) |
| `catalog.rs` | Kildene i Utforsk: adresser og svar (testet) |
| `net.rs`, `http.rs` | Søk, hurtiglager og nedlasting |
| `clip/`, `ui/clip.rs` | YouTube-klipp: verktøy, henting og klipping (delvis testet) |
| `gsync.rs` | G-Sync-innstillingen i NVIDIA-driveren |
| `desktop.rs` | Laget bak ikonene, skjermer, vinduer foran |
| `geometry.rs` | Pauseregler og plassering (testet) |
| `config.rs` | Innstillinger (testet) |
| `lang.rs` | Norsk og engelsk |
| `adopt.rs` | Overgangen fra Nordlys |
| `ui.rs`, `ui/explore.rs`, `ui/mood.rs`, `ui/tour.rs`, `thumbs.rs` | Grensesnittet |
| `install.rs` | Fast plass, snarvei og oppdatering av kopien |

Navnetrekket er tegnet etter Bricolage Grotesque (SIL Open Font License).

## Kjente begrensninger

- HDR-video vises uten tonetilpasning og kan se blass ut.
- Laget bak skrivebordsikonene er ikke dokumentert av Microsoft. En stor Windows-oppdatering kan kreve endringer i `desktop.rs`.
