# Erweiterungsideen für rahmen (nicht gebaut, nur vorgemerkt)

Stand: 2026-12-19. Setup: Samsung EM32DX, hängt quer (landscape), rahmen-Server auf dem Windows-PC.

## Collage statt ein Bild pro Slot
- Je nach Ausschnitten 1–3 Bilder gleichzeitig zeigen (zwei Hochkant-Ausschnitte nebeneinander,
  ein Quer-Ausschnitt allein, oder 1 quer + 2 hoch gestapelt).
- Beim Hinzufügen eines Bildes sollen gleich mögliche Ausschnitte markiert werden
  (hoch und/oder quer, mehrere pro Bild). Das Backend stellt daraus pro Slot ein sinnvolles Layout zusammen.
- Heute im Weg: `slots.photo_id` ist genau ein Bild; `photos.crop_portrait`/`crop_landscape` je ein Ausschnitt;
  `render.rs` rendert genau ein Bild pro Render-Key.

## Datenquellen für das Morgenbild (Info-Slot)
- Wetter (bereits vorgesehen in der Info-Slot-Idee).
- Google Kalender (Termine des Tages, OAuth nötig).
- WebUntis (Stundenplan/Entfall für drei Kinder): Vertretungsplan abfragen und ausgefallene Fächer anzeigen.
- Heute im Weg: Info-Slots (`info: true`) rendern bisher nur das Bild mit weißem Rand; es gibt noch kein Modul,
  das Textblöcke auf den Rand legt.

## Beobachtungen aus dem Test im Quermodus
- (wird beim Test ergänzt)
- Querformat funktioniert sauber: 4:3-Fotos werden auf 16:9 zugeschnitten (auto_crop_limit 35 %), Hochkant-Fotos
  bekommen weiße Ränder links/rechts. Genau dort könnte später ein zweites Hochkant-Foto stehen (Collage).
- Nach einem Wechsel der Aufhängung zeigt „Jetzt auf dem Rahmen“ sofort die neu gerechnete Vorschau,
  obwohl der Rahmen das alte Bild noch zeigt, bis er aufwacht. Kosmetisch.
- Die Tizen-App geht erst ab 5 Minuten Abstand (minDeepSleepS) in Tiefschlaf; darunter bleibt sie wach und pollt.
  Für einen Fünf-Minuten-Test am Netzteil ist das ideal, im Batteriebetrieb nicht.
- Web-App im LAN läuft über http, daher kein „Teilen → Bilderrahmen“ und keine Installation auf dem Handy (gelöst 20.12.2026: Tailscale Serve)
  (README nennt HTTPS/Tailscale als Lösung).

## Ausschnittsvorschläge (Prototyp cutout-proto/, Ergebnisse in ausschnitte/)
- Deterministisch, ca. 0,6 s pro Foto inkl. Gesichtserkennung, alles in Rust.
- Trifft gut bei Gruppen, Porträts, Tieren mit Kontrast zum Hintergrund und bei 16:9 generell.
- Schwach bei schmalen Hochformaten (16:27) auf Querfotos mit kleinem Motiv und bei Motiven ohne Kontrast
  zum Hintergrund (graue Katze in grauer Decke): dann gewinnt Sättigung oder Textur.
- Eingebaut (19.12.2026): `src/cutout.rs` rechnet beim Hochladen je Format drei Vorschläge und legt sie in der
  Tabelle `cutouts` ab (`source` auto/user, `chosen`, `suitable`). Neue Bilder sind `reviewed=0`, die App springt nach
  dem Hochladen auf `#/ausschnitte?ids=…` (auch beim Teilen aus Google Fotos). Dort: Vorschläge antippen, „eher nicht“
  für ungeeignete, „Eigener Ausschnitt“ mit Zieh-Editor pro Format, „Fertig“ oder „Später“. Ein gewählter
  Ganzes-Panel-Ausschnitt wird zu `crop_landscape`/`crop_portrait` + `fit='crop'`, abwählen → zurück auf „auto“.
  Die Bilder-Seite zeigt, wie viele Bilder noch auf Ausschnitte warten. Alte Bilder: „Vorschläge ansehen“ auf der
  Bildseite oder `POST /api/photos/{id}/cutouts/suggest`.
- Offen: die Collage-Formate (halb, Drittel, Quadrat) sind nur gespeichert, das Rendering kennt noch ein Bild pro Slot.

## Informationen neben dem Bild (eingebaut 19.12.2026, Platzhalterdaten)
- `src/info.rs`: Datenmodell `DayData` (Wetter, Kinder mit Stundenplan/Status/Notiz/Hausaufgaben, Termine, morgen),
  `placeholder()` erfindet einen Schultag. Drei Layouts: band (Foto 2560×1120 + Band), column (Foto 8:9 + Spalte),
  thirds (zwei 16:27-Fotos + Spalte). Die Fotos nehmen die gewählten Cutouts des passenden Formats.
- Layout quarter (Wunsch des Users, 19.12. abends): Foto 4:3, rechts 640 px Kacheln. Werktags Standard.
- Automatik (`layout_for`): werktags quarter; früher column morgens (volle Stundenpläne), thirds nachmittags (Hausaufgaben +
  morgen), Wochenende morgens band, sonst nur Foto. `display.info_layout` = auto|none|band|column|thirds|demo.
- Entschieden: Untis um 06:00 abrufen reicht (Schule ist gut organisiert), kein dritter Wechsel nötig.
- Render-Key je Slot (`sX-layout-pIdrRev…-iVERSION-hash`), `info::VERSION` hochzählen, wenn sich Zeichnung oder
  Platzhalter ändern. Vorschau: `GET /info-preview?layout=column&when=morning|afternoon&date=2026-12-21&photo=10`.
- Farben nach Bedeutung: grün normal, rot Entfall, gelb Vertretung/Änderung, blau Termine der Erwachsenen.
- Offen: Anbindung Untis (WebUntis-API), Google Calendar, Wetter (z. B. Open-Meteo, ohne Schlüssel); Hausaufgaben-
  Quelle unklar (Untis-Hausaufgaben oder eigene Eingabe in der App); Hochkant-Rahmen bekommen noch keine Infos;
  Layout D (Kachel auf ruhiger Bildfläche) wartet auf die Detailkarte aus cutout.rs.

## Datenquellen angebunden (20.12.2026)

Modul `src/sources/`: `weather.rs` (Open-Meteo, 4 Tage, stündlich), `ical.rs` (eigener iCal-Parser mit
RRULE DAILY/WEEKLY/MONTHLY/YEARLY, EXDATE, RECURRENCE-ID, Zeitzonen über chrono-tz), `untis.rs`
(JSON-RPC: authenticate, getTimegridUnits, getTimetable; Hausaufgaben über `api/homeworks/lessons` mit dem
Sitzungs-Cookie), `mod.rs` (Abrufplan, Cache-Tabelle `info_cache`, Cache → `DayData`, Daten-Hash im Render-Key).

- Einstellungen unter Zeitplan › Informationen (`#/infos`): Ort suchen (Geocoding von Open-Meteo), Kalender
  (Name + iCal-Adresse), Untis pro Kind (Server, Schule, Benutzer, Passwort; für Elternzugänge Typ + Id),
  Button „Verbindung testen“, „Jetzt abrufen“, Vorschau morgens/nachmittags.
- Passwörter gehen maskiert an die Web-App; die Maske beim Speichern heißt „altes Passwort behalten“.
- Abruf: Wetter stündlich, Kalender halbstündlich, Untis zur Abrufzeit (06:00) und alle 4 h bis abends;
  nach Fehlern Wiederholung nach 15 min; letzte gute Daten bleiben. Fehler landen einmal im Protokoll.
- Hinweiszeile pro Kind wird abgeleitet: „erst 9:55 los“, „schon 11:30 Schluss“, „3. Std. entfällt“,
  „5. Std. Vertretung KOCH“, „4. Std. in R20“, sonst der Vertretungstext.
- Getestet ohne Zugänge: Wetter München und der öffentliche Feiertagskalender live (layouts/echt_*.jpg);
  Untis-Transport gegen neilo.webuntis.com (unbekannte Schule → sauberer Fehler); Zuordnung mit Beispiel-JSON.
- Offen (mit Tim besprechen, sobald echte Daten da sind): Darstellung. Ohne Untis-Zugang zeigt die Kachel
  werktags „schulfrei“, das stimmt dann nicht; Doppelstunden erscheinen als zwei Blöcke; bei mehr als 8 Stunden
  werden die Blöcke schmal; zwei Kalender teilen sich eine Kachel ohne Markierung, wessen Termin es ist;
  (erledigt: Schnee, Sonne/Wolke und Mond haben eigene Symbole).
- Wetterkachel (20.12.): unter der Regenzeile eine Leiste mit den nächsten Stunden (morgens 8–18 Uhr,
  nachmittags 14–22 Uhr, alle zwei Stunden) mit Symbol und Temperatur; nachts Mond statt Sonne (`is_day`
  von Open-Meteo). Modell wählbar: DWD ICON (Endpunkt `dwd-icon`, Standard) oder Open-Meteos Auswahl.
  DWD direkt (Open Data, MOSMIX-KML) wäre deutlich mehr Aufwand; Alternative wäre Bright Sky (brightsky.dev).
- WebUntis-Elternzugang: JSON-RPC kennt die Kinder nicht; dann Typ 5 + Id des Kindes eintragen (steht in der
  Adresszeile von WebUntis). Falls eine Schule JSON-RPC abgeschaltet hat, bleibt nur die neue REST-API der App.

## Nachträge (20.12.2026)
- Gebaut seit 19.12.: Info-Spalte (Wetter mit Stundenleiste, zweiter Ort, Sonnenauf-/untergang in der
  Kopfzeile, Abfuhrkalender, Skigebiete mit bergfex-Schneebericht; Stundenplan je Kind aus WebUntis;
  Kalender aus iCal), Wetter-Overlay an leeren Tagen, Ausschnittsvorschläge beim Hochladen,
  Hinweis bei verpasster Weckzeit.
- Offen: Standort auf Dienstreise als kleine Karte (Android-Standortfreigabe?), mehrere Hochkantfotos
  nebeneinander an leeren Tagen, Nachrichten-Schlagzeilen oder Anlässe als eigene Kachel.

## Urlaube im Voraus (eingebaut 20.12.2026)
- `info.trips`: Name, von–bis, Ort (Geocoding), eigene bergfex-Skigebiete. Eingabe unter Informationen › Urlaube.
- Der laufende oder nächste Urlaub steht unten in der Wetterkachel (Spalte und Overlay): Koffer, Name,
  Countdown („noch 13 Tage“, „morgen geht's los“, „Tag 3 von 8“, „letzter Tag“), das Wetter am Anreisetag,
  sobald die 16-Tage-Vorhersage ihn erreicht (sonst „heute dort“), während des Urlaubs das Tageswetter dort,
  darunter die Schneeberichte. Ein Skigebiet, das auch in der allgemeinen Liste steht, erscheint nur einmal.
- Abruf: Wetter am Ziel alle 3 h (Open-Meteo, Modell automatisch, 16 Tage), Schneebericht stündlich, nur für
  den nächsten Urlaub. Unabhängig von `schedule.vacations` (Wochenendplan) und vom festen zweiten Ort.
- Weitere Dimensionen, noch nicht gebaut:
  - Lawinenwarnstufe am Ziel (avalanche.report für Tirol/Südtirol/Trentino als JSON/CAAMLv6,
    für Bayern lawinenwarndienst-bayern.de, Schweiz SLF) als farbige Stufe 1–5 neben dem Schnee.
  - Wassertemperatur für Badeurlaube (Open-Meteo Marine API, ohne Schlüssel).
  - Erinnerungen je Urlaub mit Fälligkeit („Skipass kaufen“ 7 Tage vorher, „Vignette“, „Winterreifen“),
    erscheinen als Zeile, wenn sie dran sind.
  - Webcam-Bild des Skigebiets an leeren Tagen statt Foto (bergfex verlinkt Webcams).
  - Mehrere Urlaube zugleich zeigen, wenn zwei dicht hintereinander liegen; Countdown zu den Schulferien.

## Web-App neu aufgeteilt (20.12.2026)
- Tabs Jetzt, Programm, Bilder, Infos, Einstellungen (statt Zeitplan). Entwurf auf der Leinwand
  „rahmen Web-App: neue Aufteilung“ (claude.ai, privat).
- Eine Urlaubsliste statt zwei; Schalter „Tage wie Wochenende“ je Urlaub.
- Protokoll zeigt 100 Einträge, Filter „Nur Probleme“; die Übersicht zählt nur Fehler. Die Warnung
  `scheduledWake=ERR TypeMismatchError … refreshTime=` im Startbericht der Rahmen-App ist nur eine fehlschlagende
  Diagnose-Abfrage, kein Weckproblem.
- Drag-and-drop für mehrere Bilder. „Teilen → Bilderrahmen“ aus Android: über Tailscale Serve vorbereitet, aber aus, bis die Anmeldung steht
  (installierbare PWA mit share_target).

## Anmeldung (gebaut 20.12.2026, src/auth.rs)
Tims Vorgabe dazu: rein lokal ohne Tailscale muss immer gehen, auch mit Einschränkungen.
Tims Vorgabe: im WLAN reicht ein Passwort, über Tailscale nur Passkey; Passkeys werden im WLAN eingerichtet.
- Offen bleibt nur, was der Rahmen braucht: `/api/v1/device/*` und `/install/*`.
- Erster Start: solange kein Passwort gesetzt ist, legt man es im WLAN fest (nur aus dem LAN). Gespeichert als
  Argon2-Hash in der DB; Anmeldung setzt ein langlebiges Sitzungs-Cookie (HttpOnly, Secure über HTTPS,
  SameSite=Lax), Fehlversuche gebremst.
- „Im WLAN“ heißt: Absender aus 192.168.x/10.x/172.16–31.x und keine Weiterleitungs-Header. Was über
  `tailscale serve` kommt (127.0.0.1 mit X-Forwarded-For/Tailscale-Headern) oder direkt an die 100.x-Adresse,
  gilt als fern: dort nur Passkey, Passwort-Anmeldung abgelehnt.
- Passkeys (WebAuthn, selbst geprüft mit p256/rsa statt webauthn-rs, das OpenSSL bräuchte; ES256 und RS256,
  ohne Attestation) brauchen HTTPS und gehören zur ts.net-Adresse. Einrichten: im WLAN
  angemeldet unter Einstellungen › Zugang „Gerät hinzufügen“ → Einmalcode (10 Min.) bzw. QR mit der ts.net-
  Adresse; das Handy öffnet sie über Tailscale, gibt den Code ein und legt den Passkey an. Liste der Passkeys
  mit Name und letzter Nutzung, einzeln widerrufbar.
- Prüfen: kommt das Cookie beim Teilen-POST (`/share`) aus der installierten App mit?
- iPhone-Teilen: Safari kennt kein share_target. Weg: Kurzbefehl (Shortcuts) im Teilen-Menü, der das Bild
  an `/share` bzw. `/api/photos` schickt, mit eigenem widerrufbarem Geräte-Schlüssel (Kurzbefehle können
  keine Passkeys). Nach dem Android-Test.
- Zugriff von unterwegs ohne Tailscale auf jedem Handy: Tailscale Funnel (öffentlich, nur Passkey), seit 20.12. an. Rahmen-Routen
  sind dafür schon auf WLAN beschränkt (`auth::lan_only`).
