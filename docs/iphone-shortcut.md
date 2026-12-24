# Sharing pictures from an iPhone

Safari offers no share target for web apps, so on an iPhone a Shortcut (the Shortcuts app) sends
the pictures to rahmen. It uses a key that can only add pictures. The key cannot see pictures,
settings, tiles or anything else, so a phone that gets lost or synced to iCloud gives nothing away.
Revoke the key in the web app and it stops working at once.

The key still lets anyone who has it add pictures (at most one per request and 100 a day).
So **don't share or export the Shortcut** (it contains the key), and revoke the key if it leaks.

## 1. Make the key

In the web app, open **Settings › Access** and press **Share from iPhone**. You can first type a
name such as "Kim's iPhone" into the name field: pictures sent with the key show that name as the
giver. The key is shown **only once**, together with the address the Shortcut posts to:

- `https://<your-pi>.<tailnet>.ts.net/api/photos` if Tailscale Funnel is set up (works at home and away),
- otherwise the address of the page, e.g. `http://raspberrypi.fritz.box:8765/api/photos`
  (home Wi-Fi only).

Copy the key into a note on the iPhone for the next step. Delete the note afterwards.

## 2. Build the Shortcut

In the **Shortcuts** app: **+** (new shortcut), then:

1. Tap **ⓘ** (details) › switch on **Show in Share Sheet**. Under *Receive*, choose **Images** only.
2. Add **Repeat with Each** and choose **Shortcut Input**. Everything below goes inside the repeat,
   so several pictures can be shared at once.
3. Add **Convert Image**: *Repeat Item* to **JPEG** (rahmen does not read the iPhone's HEIC
   format). Leave *Preserve Metadata* on, so the date the picture was taken is kept.
4. Add **Get Contents of URL** with the address from step 1. Tap **Show More**:
   - *Method*: **POST**
   - *Headers*: add one with the key `Authorization` and the value `Bearer `, a space, then the key.
   - *Request Body*: **Form**. Add a field of type **File** with the key `file` and the value
     *Converted Image*.
5. Optional: add **Show Notification** with *Contents of URL*. The answer is
   `{"added":1,"existing":0,…}` for a new picture, or `"existing":1` when rahmen has it already.

Name the Shortcut "rahmen". It now shows up in the share sheet of the Photos app.

## 3. Use it

In Photos: select one or more pictures › Share › **rahmen**. The pictures land in the library
like uploaded ones, with the key's name as the giver.

If it fails:

- **401**: the key is wrong, or it was revoked. Check the space after `Bearer`.
- **403**: the address is not `/api/photos`, or the method is not POST.
- **"not a picture format I can read"** in `errors` (answer 200, `"added":0`): the picture went
  as HEIC. Check the **Convert Image** step (JPEG) and that *Get Contents of URL* sends the
  *Converted Image*, not the Shortcut Input.
- **413**: the picture is larger than 30 MB. **429**: the key has sent 100 pictures today.
- **507**: the server's disk is nearly full.
- **No connection** away from home: the `ts.net` address needs Tailscale Funnel on the server.
  The home address only works on the home Wi-Fi.

---

## Kurz auf Deutsch

1. Web-App: **Einstellungen › Zugang › Vom iPhone teilen**, vorher gern einen Namen eintragen
   („Kims iPhone“). Schlüssel und Adresse werden nur einmal gezeigt.
2. App **Kurzbefehle**: neuer Kurzbefehl, **ⓘ › Im Share-Sheet anzeigen**, Eingabe nur **Bilder**.
3. **Wiederholen mit jedem** Element der *Kurzbefehleingabe*, darin:
   - **Bild konvertieren**: *Wiederholungsobjekt* in **JPEG**.
   - **Inhalte von URL abrufen**: die Adresse, Methode **POST**, Header `Authorization` =
     `Bearer ` + Schlüssel, Anfragetext **Formular** mit einem Feld vom Typ **Datei**, Schlüssel
     `file`, Wert *Konvertiertes Bild*.
4. Kurzbefehl „rahmen“ nennen. In Fotos: Bilder auswählen › Teilen › **rahmen**.
   Steht in `errors` „kein Bildformat, das ich lesen kann“, ging das Bild als HEIC hinaus: den
   Schritt **Bild konvertieren** (JPEG) prüfen und als Feldwert *Konvertiertes Bild* nehmen.

Der Schlüssel kann nur Bilder hinzufügen (eines je Anfrage, 100 am Tag). Den Kurzbefehl nicht
teilen oder exportieren, er enthält den Schlüssel. Geht das Handy verloren oder der Schlüssel in
falsche Hände, unter Einstellungen › Zugang widerrufen.
