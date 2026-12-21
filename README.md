# rahmen

Ein Programm für den Samsung **EM32DX** (32″ Farb-E-Paper, E Ink Spectra 6), das auf einem
Raspberry Pi im Heimnetz läuft. Es

- stellt dem Rahmen zu festen Zeiten ein neues Bild bereit (Werktag und Wochenende getrennt,
  Feiertage je Bundesland und Urlaub wie Wochenende) und sagt ihm, wann er wieder aufwachen soll;
- rechnet jedes Foto passend für die sechs Tintenfarben um (Ausschnitt oder ganzes Bild,
  Farbanpassung, Rasterung) und dreht es für hochkant oder quer hängende Rahmen;
- bringt eine Web-App fürs Handy mit: was gerade am Rahmen hängt, das Programm der nächsten
  Tage (anderes Bild, festhalten, selbst wählen), Anlässe wie Geburtstage, Bilder hochladen,
  Ausschnitt wählen, Zeitplan, Ausrichtung und Akkustand;
- schlägt nach dem Hochladen Ausschnitte vor (Gesichter, Motiv, Bildschärfe; ohne Cloud, ohne KI-Dienst):
  ganzes Panel quer und hochkant, dazu das 4:3-Bild neben der Info-Spalte. Man tippt an, was gefällt,
  oder zieht eigene Ausschnitte;
- zeigt neben dem Bild eine Spalte mit Informationen, sobald es etwas zu zeigen gibt (sonst bleibt das
  ganze Bild, das Wetter kommt als kleine Box in die Ecke): den kompletten Stundenplan jedes Kindes aus
  WebUntis (ein Zugang pro Kind; Entfall rot, Vertretung und Raumwechsel gelb, dazu eine Zeile wie „erst
  8:50 los“; nachmittags und an freien Tagen vor einem Schultag der Plan des nächsten Tages), die Termine
  der Erwachsenen aus iCal-Kalendern (etwa die private iCal-Adresse eines Google-Kalenders, mit
  Verbindungsprüfung) und das Wetter (Modelle des Deutschen Wetterdienstes oder Open-Meteos Auswahl,
  abgerufen über Open-Meteo; Tageswert plus die nächsten Stunden mit Symbol, Sonnenauf- und -untergang,
  dazu wahlweise ein zweiter Ort, etwa das Urlaubsziel). Skigebiete lassen sich in der Web-App bei
  bergfex suchen und hinzufügen; jedes bekommt aus seinem Schneebericht eine Zeile in der Wetterkachel
  mit Schneehöhe Berg und Tal, Neuschnee und offenen Liften. Ein Abfuhrkalender (viele Landkreise bieten ein
  iCal-Abo je Adresse; für den AWB Landkreis Karlsruhe sucht die Web-App ihn nach Ort, Straße und
  Hausnummer) wird erkannt und landet als Zeile in der Wetterkachel statt unter den Terminen: der
  nächste Termin jeder Tonne, „Morgen: Restmüll · Wertstoff Do 7.1.“; nachmittags Hausaufgaben und der
  Blick auf morgen. Zugangsdaten bleiben in
  der lokalen Datenbank. Untis wird um 06:00 geholt (einstellbar) und danach alle vier Stunden, Kalender
  halbstündlich, Wetter stündlich.

Auf dem Rahmen läuft die App aus [tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx)
(MIT, Carl Partridge). `rahmen` spricht dieselbe Geräte-Schnittstelle wie Tesserae, die App läuft
also unverändert. Es ist eine einzige Programmdatei ohne Abhängigkeiten.

## Auf dem Raspberry Pi installieren

Auf dem Pi (jedes Modell, 32 oder 64 Bit; auch jeder andere Linux-Rechner mit systemd) im Terminal:

```sh
curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
```

Das Skript lädt die passende Version, prüft sie, richtet den Dienst ein und nennt am Ende die Adresse
für den Browser, etwa `http://raspberrypi.local:8765`. Dort legst du beim ersten Öffnen das Passwort fest.

- **Updates:** in der Web-App unter **Einstellungen › Version und Updates** auf „Jetzt aktualisieren“
  tippen, oder auf dem Pi `sudo rahmen update`. Vorher wird die Datenbank gesichert
  (`/var/lib/rahmen/backup`). Das Installationsskript noch einmal auszuführen geht auch.
- **Passwort vergessen:** auf dem Pi `sudo rahmen set-password`.
- Bilder und Einstellungen liegen in `/var/lib/rahmen`, das Programm in `/opt/rahmen`. Für eine
  angeschlossene Festplatte `RAHMEN_DATA=/mnt/platte/rahmen` in `/etc/default/rahmen` eintragen.
- Selbst gebaut: `sudo sh deploy/install.sh ./rahmen` installiert eine eigene Programmdatei.

**Gib dem Pi im Router eine feste IP-Adresse.** Der Rahmen merkt sich die Adresse, unter der er
seine App installiert hat. Ändert sie sich, verliert er seine Verbindung.

## Den Rahmen einrichten (einmalig)

Das ist der aufwendige Teil, weil Samsung die App signiert haben will. Die Schritte im Detail
stehen im Repository von tesserae.em32dx. Kurz gefasst:

1. Auf dem PC **Tizen Studio** mit *Samsung Certificate Extension* (2.0.73 oder neuer) und
   *TV Extensions* installieren. Ein kostenloses Samsung-Konto genügt.
2. Am Rahmen den **Entwicklermodus** einschalten, mit der IP des PCs. Dann
   `sdb connect <rahmen-ip>:26101` und `sdb shell 0 getduid` für die DUID des Rahmens.
3. Im **Certificate Manager** ein Samsung-TV-Zertifikat auf **Partner**-Stufe für diese DUID
   anlegen (braucht beim Fertigstellen Internet; den Assistenten nicht abbrechen).
4. tesserae.em32dx klonen, in `app/config.json` eintragen:
   `"serverUrl": "http://<pi-adresse>:8765"` und `"installUrl": "http://<pi-adresse>:8765/install"`.
   Dann das Paket mit deinem Zertifikat bauen (`.wgt`).
5. In der Web-App unter **Einstellungen › Rahmen-App › .wgt hochladen** das Paket hochladen.
6. Am Rahmen in der E-Paper-App als Inhaltsquelle **Benutzerdefiniert** wählen und
   `http://<pi-adresse>:8765/install` eintragen.
7. Der Rahmen startet neu, installiert die App und meldet sich. In der Web-App erscheint
   „Ein Rahmen meldet sich“ → **Verbinden**.
8. Unter **Einstellungen › Rahmen** das **Testbild** einschalten und prüfen, ob der Pfeil an der Wand
   nach oben zeigt. Sonst die Ausrichtung umstellen.

## Selbst bauen

```sh
cargo build --release                      # für diesen Rechner
cargo zigbuild --release --target armv7-unknown-linux-musleabihf   # für den Pi (statisch)
cargo test
TESSERAE_APP=/pfad/zu/tesserae.em32dx/app node tests/panel_compat.js http://localhost:8765
```

`tests/panel_compat.js` lässt die echte Logik der Rahmen-App gegen einen laufenden Server laufen
(Verbinden, Bild holen, 304 beim nächsten Aufwachen, Schlafdauer).

## Anmeldung

Beim ersten Öffnen legt man im WLAN ein Passwort für den Haushalt fest; damit melden sich alle im WLAN an
und bleiben angemeldet. Ohne Anmeldung erreichbar bleibt nur, was der Rahmen selbst braucht
(Geräteschnittstelle, `/install`, `/renders`). Von außen, also über Tailscale, geht das Passwort nicht, nur ein
Passkey: unter **Einstellungen › Zugang** zu Hause einen Code holen (10 Minuten gültig, mit QR-Code), auf dem
Gerät die HTTPS-Adresse öffnen, Code eingeben, Passkey anlegen. Passkeys lassen sich dort einzeln entfernen.
Passwort vergessen oder neu setzen: auf dem Server im Projekt- bzw. Datenordner `rahmen set-password` aufrufen
(fragt zweimal, beendet alle Passwort-Anmeldungen, Passkeys bleiben; geht auch bei laufendem Server).

## Handy: von unterwegs und „Teilen → Bilderrahmen“

Freiwillig: Ohne das hier funktioniert alles im WLAN, nur nicht von unterwegs und nicht „Teilen“ aus Android
(Android bietet die Web-App als Teilen-Ziel nur über HTTPS an).

Tailscale läuft dafür **nur auf dem Server**, mit Funnel: die Web-App ist unter `https://<name>.<netz>.ts.net`
im Internet erreichbar, die Handys brauchen keine App und kein Konto.

```powershell
& "C:\Program Files\Tailscale\tailscale.exe" funnel --bg 8765
```

(einmalig, bleibt über Neustarts bestehen; abschalten mit `tailscale funnel --https=443 off`). Von außen gilt
nur ein Passkey, das Passwort nicht; die Rahmen-Routen (`/install`, `/renders`, Geräteschnittstelle) sind von
außen gesperrt.

Je Handy einmal: zu Hause unter **Einstellungen › Zugang › Gerät für unterwegs einrichten** einen Code holen,
den Link bzw. QR-Code öffnen, **Passkey anlegen**. Dann in Chrome im Menü **Zum Startbildschirm hinzufügen ›
Installieren**. Danach steht „Bilderrahmen“ im Teilen-Menü von Google Fotos und der Galerie. Der Rahmen selbst
bleibt bei http im LAN.

## Noch nicht drin

- Akkustand und Textzeile der Anlässe auf dem Bild
- Collagen aus mehreren Ausschnitten
- Gelöschtes landet 30 Tage im Papierkorb.
- Google-Fotos-Auswahl
