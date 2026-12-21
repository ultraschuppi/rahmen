# rahmen – Notizen für die Arbeit am Projekt

Rust/axum-Server für den Samsung EM32DX (Spectra-6-E-Paper, 2560×1440) mit der Tizen-App
tesserae.em32dx (github.com/partridgeworks/tesserae.em32dx). Code-Kommentare Englisch, Commits Deutsch.
Zweisprachig (Englisch Standard, Deutsch): Texte stehen als Paar im Code, `tr!("Saved", "Gespeichert")` in Rust
(Sprache der Anfrage: `x-lang` der Web-App, sonst Accept-Language), `trh!(…)` für Bild und Protokoll
(Haushaltssprache `settings.language`, vom ersten Browser vorbelegt), in web/app.js `t('Save', 'Speichern')`
(Browsersprache oder eigene Wahl in localStorage). Siehe `src/i18n.rs`. Neue Texte immer in beiden Sprachen;
Logik nie an Anzeigetexten festmachen. README Englisch mit deutscher Kurzanleitung. Das Repo ist öffentlich: keine persönlichen Daten in getrackte Dateien. Echte Adressen,
MAC, DUID und Tailnet-Namen stehen in `CLAUDE.local.md` (nicht in Git); hier nur Platzhalter.

## Bauen und testen (Windows-PC von Tim)

Das Projekt liegt in `C:\Users\<user>\rahmen`, die Quelle der Rahmen-App daneben in `C:\Users\<user>\tesserae.em32dx`.
Der Server wird aus dem Projektordner gestartet, damit `.\rahmen-data` gefunden wird.

```powershell
cargo build --release          # web/ ist per include_str! eingebettet: nach JS/CSS-Änderungen neu bauen
cargo test --release           # 34 Tests + 3 ignorierte (echte bergfex-Seite, Länderindex, Vorschau)
.\rahmen.exe                   # lauscht auf 0.0.0.0:8765, Daten in .\rahmen-data (RAHMEN_DATA, RAHMEN_LISTEN)
```

- Liegt der Ordner unter einem sehr langen Pfad, bricht der Linker: `CARGO_TARGET_DIR` auf einen kurzen
  Pfad setzen und die fertige exe daneben kopieren. `git clone -c core.longpaths=true`.
- `rahmen.exe`, `rahmen-data/` und `target/` sind in .gitignore. `layouts/` (Vorschau-JPGs) bleibt untracked.
- Die Windows-Firewall hat eine programmbezogene Regel „rahmen“ für `C:\Users\<user>\rahmen\rahmen.exe` (eingehend
  TCP 8765, Profile Öffentlich und Privat). Nach einem Umzug der exe braucht es eine neue Regel (netsh, als Admin).
- Server-Logs in UTC; lokal ist UTC+1.
- Vorschau der Info-Bilder ohne Rahmen: `GET /info-preview?layout=quarter|photo&when=morning|afternoon[&date=YYYY-MM-DD]`
  (`quarter` = Spalte rechts, `photo` = Bild mit Wetter-Overlay), `when=evening` für das Abendbild. Nutzt die echten Daten.

## Der echte Server läuft auf heimat (Raspberry Pi, seit 21.12.2026)

- heimat: Raspberry Pi 3 B, Raspbian 9 (stretch, armv7l), IP 192.168.1.30 (fest in der Fritz!Box), SSH als
  `pi@heimat` mit dem Schlüssel `~/.ssh/id_ed25519` dieses PCs, `sudo` ohne Passwort.
- Dienst `rahmen` (systemd, Benutzer `rahmen`), Programm `/opt/rahmen/rahmen` (Link in /usr/local/bin), Daten `/var/lib/rahmen`.
  Log: `sudo journalctl -u rahmen`. Datenbank lesen: `sudo python3` mit sqlite3 (`mode=ro`), sqlite3-CLI fehlt.
- Neue Version ausrollen: `cargo zigbuild --release --target armv7-unknown-linux-musleabihf` (statisch, läuft
  auf dem alten glibc; zig per winget, PATH aus der Registry nachladen), dann
  `scp target/armv7-unknown-linux-musleabihf/release/rahmen deploy/install.sh pi@heimat:~`
  und `ssh pi@heimat 'sudo sh install.sh ./rahmen'`. Test-Binaries liegen unter
  `target/armv7-…/release/build/rahmen/<hash>/out/`. Für einen Test des Update-Knopfs mit `RAHMEN_ASSET=rahmen-linux-armv7` bauen.
- Releases: Tag `vX.Y.Z` (= Version in Cargo.toml) → `.github/workflows/release.yml` baut armv6/armv7/arm64/x86_64
  (musl, zigbuild) und legt Release mit SHA256SUMS und install.sh an. Update-Knopf: `src/update.rs`, `#/version`.
- Rahmen-App: der Server baut und signiert sie selbst (`src/tizen.rs`, App-Dateien in `frame-app/` aus
  tesserae.em32dx eingebettet), sobald in der Web-App (Einstellungen › Rahmen-App) author.p12 + distributor.p12
  + Passwort hochgeladen sind (Schlüssel in kv `tizen.signing`). Neu gebaut wird, wenn sich App-Dateien oder
  Server-Adresse ändern; Version `0.1.N` mit Zähler `tizen.build`. Signatur-XML ist byteweise wie Tizen Studios
  (Test `tizen_studio_package` mit RAHMEN_TEST_WGT). Samsung-Login für neue Zertifikate geht nur an
  `http://localhost:4794/signin/callback` (andere redirect_uri lehnt Samsung ab). Daher `src/samsung.rs`: Helfer-Skript
  (Windows: .cmd zum Doppelklicken, startet ihren PowerShell-Teil als Skriptblock; `irm|iex` blockt Defender, .ps1 die Ausführungsrichtlinie; Mac/Linux: `curl|perl`; mit Einmalcode) lauscht dort und reicht Samsungs POST als
  Formular an `/frame-cert/samsung` weiter; der Server macht Schlüssel, CSRs und ruft svdca.samsungqbe.com
  (v3/authors, v3/distributors, Partner). DUID per sdb-Protokoll (Port 26101, `shell:0 getduid`).
- Der PC-Server (`rahmen.exe`, `rahmen-data`) ist abgeschaltet und nur noch zum Entwickeln/Testen da.

## Daten: nur über die Web-App ändern

- `GET /api/settings` liefert `{settings, mounts, states, battery_estimate}`; `PUT /api/settings` nimmt NUR das
  innere `settings`-Objekt. Ein PUT mit der äußeren Hülle hat am 20.12.2026 alle Einstellungen auf Standard gesetzt
  und die Untis-Passwörter gelöscht. Einstellungen deshalb über die Web-App ändern; wenn doch per API, vorher
  Kalender- und Kinderzahl prüfen und nie mit leerer Kinderliste speichern.
- Untis-Passwörter und Kalender-Geheimlinks werden nur in der Web-App eingegeben, nie in Code oder Chat.
  Passwörter kommen maskiert („••••••••“) zurück und bleiben beim PUT nur, wenn in der DB eines steht.
- `rahmen-data/rahmen.db` (SQLite, WAL) enthält Einstellungen, Zugangsdaten, Fotos, Geräte. Kein Backup in Git.

## Datenquellen (src/sources/)

- Wetter: Open-Meteo, Modell DWD ICON wählbar, Sonnenauf-/untergang; zweiter Ort optional (Urlaubsziel).
- Kalender: iCal-Abos (Google-Geheimlinks), Verbindungstest in der Web-App.
- Abfuhrkalender: AWB Landkreis Karlsruhe, iCal je Adresse, Adresssuche in der Web-App.
- WebUntis: je Kind ein Login. Die Schule gibt Schülern nur den Klassenplan und nur den nächsten Schultag frei
  (JSON-RPC -7004 „no allowed date“, REST 403), daher tageweiser Klassenplan. Bei Untis-Fehlern zuerst an
  Freigaben der Schule denken, nicht an Zugangsdaten. Abruf um 06:00 reicht.
- Urlaube: `info.trips` (Name, von–bis, Ort, Skigebiete, `weekend` = Tage nach Wochenendplan); der laufende
  oder nächste steht mit Countdown,
  Wetter am Ziel (16 Tage, Cache-Key `trip-…`) und Schnee unten in der Wetterkachel (`TripView`), beides erst
  ab 14 Tage vorher (`TRIP_DETAIL_DAYS`), davor nur der Countdown.
- Skigebiete: `info.ski` ist eine Liste, per Namenssuche (`POST /api/info/ski-search`) aus den
  bergfex-Länderseiten der Schneeberichte (AT, DE, CH, Südtirol, IT, FR; Index einmal täglich im Cache).
  Je Gebiet eine Zeile in der Wetterkachel. bergfex steht hinter Cloudflare: curl und PowerShell bekommen 403,
  der ureq/rustls-Client des Servers (UA `rahmen/0.1.0`) bekommt die echte Seite. Geparst werden `<dt>/<dd>`-Paare;
  „Talabfahrt“ beginnt auch mit „Tal“, daher exakte Schlüssel. Slowenien/Tschechien gibt es dort nicht.

## Layout (src/info.rs)

Tim will ein einziges Design: 640-px-Spalte rechts mit Kacheln (Wetter mit Stundenleiste, zweiter Ort,
Skigebiete; Stundenplan je Kind mit Farbcode, nachmittags je Kind heute und nächster Schultag; Hausaufgaben;
Kalender mit Abschnitten Heute / Morgen (nachmittags) / „Die nächsten Tage“ = mehrtägige Termine der nächsten
7 Tage, je Kalender `multiday`; bei Platzmangel fällt nachmittags zuerst „Heute“, dann „Die nächsten Tage“ weg,
„Morgen“ bleibt – Tims Wunsch). Abendbild = jeder spätere Termin ab 18:00 (`sched::EVENING`, Standard 20:00):
Wetter, Termine und Stundenplan vom nächsten (Schul-)Tag, Hausaufgaben bleiben. Untis-Abrufe behalten die Stunden
von heute aus früheren Abrufen (`keep_days`). Beispielbilder: `cargo test --release preview_placeholder --
--ignored --nocapture` (Temp-Ordner). Die Spalte nur, wenn es
etwas zu zeigen gibt; sonst nur das Bild mit Wetter-Overlay in der Ecke. Keine neuen Layouts, neue Elemente in
die Kachelspalte (`draw_quarter`) und ins Overlay (`render_overlay`). Rahmen hängt QUER (mount `landscape`).
`info::VERSION` hochzählen, wenn sich das Zeichnen ändert (Render-Cache). Akku: letzter gemeldeter Stand
(`Weather.battery`, auf 5 % gerundet) unten rechts in der Spalte bzw. als Plakette im Foto.

## Rahmen und Netz (Stand 21.12.2026)

- Rahmen: IP 192.168.1.20, MAC aa-bb-cc-dd-ee-ff, DUID <DUID>, Tizen 8.0, in der Fritz!Box „Samsung“.
  Aufwecken: kurzer Druck auf die Power-Taste. Im Tiefschlaf ist WLAN aus und sdb weg.
- Server: heimat 192.168.1.30 (siehe oben). Früher PC 192.168.1.10 (NETGEAR-WLAN-Stick, trennte sich oft;
  Energieverwaltung seit 20.12. aus). Bei „Failed to fetch“ auf dem Rahmen zuerst `/api/log` („Rahmen holt
  /install/sssp_config.xml“ = Kontakt) prüfen; ein Handy-Test auf http://heimat:8765 trennt Server- von Rahmen-Seite.
- App-Konfiguration: `tesserae.em32dx/app/config.json` mit `serverUrl http://192.168.1.30:8765` und
  `installUrl http://192.168.1.30:8765/install` (lokale Änderung, nicht im Upstream-Repo). Die App holt bei
  jedem Start `/install/sssp_config.xml`. Fehlerseite „Cannot reach Tesserae“ nach vier Fehlversuchen.
- Tizen Studio 6.1 in C:\tizen-studio: `tools\sdb.exe connect 192.168.1.20` (Port 26101),
  `sdb shell 0 was_kill TessEM32dx.Tesserae` / `was_execute …` startet die App neu; `debug` liefert keinen Port.
  Signieren mit `tizen package` über `tools/tizen-cli.sh` (TIZEN_CLI). Partner-Zertifikat Profil „Rahmen“ in
  C:\Users\<user>\SamsungCertificate\Rahmen, gültig bis 2027-12-19. Pakete des Tizen-Paketmanagers in einem
  normalen PowerShell-Fenster installieren (die App-Shells setzen NoDefaultCurrentDirectoryInExePath).
- Von unterwegs: Tailscale Funnel auf heimat (seit 21.12.2026), `https://heimat.tailnet-name.ts.net` →
  127.0.0.1:8765, öffentlich im Internet; Handys brauchen kein Tailscale. Außen nur Passkey, Rahmen-Routen gesperrt.
  Abschalten auf heimat: `sudo tailscale funnel --https=443 off`. Tailscale dort aus dem statischen Paket
  (pkgs.tailscale.com, das Installationsskript kennt stretch nicht mehr). Funnel auf dem PC ist aus.
- Verpasste Weckzeit: der Server warnt in Log und Web-App, wenn sich der Rahmen 20 Minuten nach `next_wake`
  nicht gemeldet hat.

## Arbeitsweise mit Tim

- Pushen darf Claude selbst, wenn es sinnvoll ist (Tims Freigabe vom 20.12.2026). Commits auf Deutsch, was und warum.
- Erst Daten und Funktion, dann Feinschliff; Vorschaubilder zeigen statt lange beschreiben.
- Selbstständig arbeiten, nicht nachfragen, außer bei echten Weichen.
- Erweiterungsideen stehen in docs/ERWEITERUNGSIDEEN.md.

## Web-App (web/app.js, Stand 20.12.2026)

Fünf Tabs: Jetzt, Programm, Bilder, Infos, Einstellungen. Infos (`#/infos`) und Einstellungen (`#/einstellungen`)
sind Übersichten mit je einer Zeile pro Bereich; Unterseiten `#/infos/wetter|urlaube|ski|kalender|schule` und
`#/zeitplan`, `#/rahmen`, `#/farben`, `#/app`, `#/protokoll`. Seiten, die Einstellungen ändern, laufen über
`settingsPage()` (eigenes Speichern, zeichnet nach jedem Speichern mit der Antwort des Servers neu).
`schedule.vacations` gibt es nur noch für alte Daten: `Settings::migrate` macht beim Laden Urlaube daraus.
Bilder lassen sich auf jede Seite ziehen (mehrere auf einmal). Nach einem Umbau die Seite im Browser neu laden.

## Anmeldung (src/auth.rs, Stand 20.12.2026)

Im WLAN ein Haushaltspasswort (Argon2 in `settings`-Key `auth.password`), über Tailscale nur Passkeys, die man
zu Hause mit Einmalcode unter Einstellungen › Zugang einrichtet. Rein lokal ohne Tailscale muss immer gehen.
„WLAN“ = private Absender-IP ohne Weiterleitungs-Header und ohne `.ts.net`-Host. Offen ohne Anmeldung: Seite,
Symbole, `/api/auth*`; nur aus dem WLAN, aber ohne Anmeldung (`auth::lan_only`): Geräteschnittstelle, `/install`,
`/renders`. Neue Daten-Routen gehören in den `ui`-Router
(hinter `auth::require`). Passwort am Server neu setzen: `rahmen set-password`. Testinstanzen auf der Datenkopie brauchen beim ersten Aufruf ein eigenes Passwort.
Nie zwei `db.conn()` gleichzeitig halten (Mutex, hängt den Server auf).
