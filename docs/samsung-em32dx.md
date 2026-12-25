# Samsung EM32DX

The 32″ colour frame (E Ink Spectra 6, 2560 × 1440, on mains power). It runs the app from
[tesserae.em32dx](https://github.com/partridgeworks/tesserae.em32dx) (MIT, Carl Partridge).

Samsung only runs apps signed with a certificate that belongs to your frame. rahmen builds and
signs the app itself; it only needs that certificate, which you get with your Samsung account.
You do not need Tizen Studio or any developer tools.

**You need:** rahmen running ([Installing rahmen](install.md)), a computer (Windows, macOS or
Linux) for this one-time setup, and a free Samsung account. All of it works at home only; the
address from outside is not needed.

## Steps

1. On the frame, switch on **developer mode** and enter the server's IP address as the developer
   computer's address.
2. On a computer, open the web app, go to **Settings › Frame app**, wake the frame (short press on
   the power button) and tap **Get from the frame**: the server reads the frame's device ID (DUID).
3. Tap **Continue**.
   - Windows: download the offered file `rahmen-samsung.cmd` and double-click it.
   - macOS and Linux: paste the line shown into a terminal.

   Your browser opens Samsung's sign-in. After you sign in, the server gets the certificate from
   Samsung, builds the app with its own address and signs it (and again after every update).
   Samsung only accepts this sign-in on the computer you start it from, which is why this small
   helper is needed; it ends by itself.

   <img src="img/frame-app.png" width="300" alt="Settings › Frame app: the address for the frame, and the two steps to the certificate">

   A certificate you already have from Tizen Studio (author.p12, distributor.p12) can be uploaded
   on the same page instead.
4. On the frame, in the e-paper app, choose **Custom** as the content source and enter the
   address the **Frame app** page suggests, e.g. `http://raspberrypi.fritz.box:8765/install`.
   rahmen suggests a name that leads to the server on your network; the app then uses exactly the
   address you typed. If the frame does not get through, enter the IP address the page shows
   instead.
5. The frame restarts, installs the app and reports. The web app shows “A frame is calling in” →
   **Connect**.

   <img src="img/frame-calling-in.png" width="300" alt="The card “A frame is calling in” with the Connect button">

6. Under **Settings › Frame**, switch on the **test pattern** and check that the arrow on the wall
   points up. If not, change how the frame hangs.

   <img src="img/test-pattern.png" width="300" alt="The test pattern: an arrow that must point up, and the six ink colours">

## Good to know

- The frame keeps using the address you entered in step 4. If the server moves to another
  computer, the frame keeps asking the old address until you enter the new one on the frame
  (step 4 again); **Settings › Frame app** shows which one to enter.
- The frame fetches its picture at the wake times you set and sleeps in between. If it does not
  report within 20 minutes of a wake time, the web app and the log say so.
- A frame hanging in portrait gets the information as a strip below the photo instead of a column
  beside it.
