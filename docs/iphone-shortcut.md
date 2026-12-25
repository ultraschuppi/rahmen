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

- `https://<your-pi>.<tailnet>.ts.net/api/photos` with the [address from outside](from-outside.md) (works at home and away),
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
