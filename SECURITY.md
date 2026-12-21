# Security

Please report security problems privately: **Security › Report a vulnerability** on this repository
(GitHub private advisory), not as a public issue.

How access works, so you can judge a finding:

- At home (private sender address, no forwarding headers) the web app asks for the household
  password (Argon2). From outside, for example through Tailscale Funnel, only passkeys are
  accepted; they are set up at home with a one-time code.
- The frame's routes (device API, `/install`, `/renders`) answer only on the home network.
- Passwords for WebUntis and calendar links are stored in the database in `/var/lib/rahmen`
  (readable by the service user only) and are never sent back to the browser in full.
