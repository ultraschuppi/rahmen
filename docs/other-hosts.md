# Other ways to run it

A Raspberry Pi is the easy way ([Installing rahmen](install.md)), but it does not have to be one.
rahmen is a single program file without dependencies (it even brings its own certificate store).
Ready-made builds exist for Linux on x86_64, arm64, armv7 and armv6; anything else builds from
source with `cargo build --release`.

What the computer has to do:

- be on at the frame's wake times (the frame fetches its picture then; in between, nothing happens);
- be in the same network as the frame, so the frame reaches it on port 8765, and keep its address
  (a name the router resolves, or a fixed IP);
- give rahmen a folder for its data (`RAHMEN_DATA`, a few hundred MB with many photos).

## Any Linux computer with systemd

A mini PC, an old laptop, a home server, a VM: the install script works as on a Pi.

```sh
curl -fsSL https://github.com/ultraschuppi/rahmen/releases/latest/download/install.sh | sudo sh
```

## A NAS or a Linux computer with Docker

Synology Container Manager, QNAP Container Station, TrueNAS, Unraid and the like: use the image
`ghcr.io/ultraschuppi/rahmen` (amd64, arm64, armv7, armv6), with **host networking**, the data
folder on a share, and restart set to always:

```sh
docker run -d --name rahmen --network host --restart unless-stopped \
  -v /volume1/docker/rahmen:/data ghcr.io/ultraschuppi/rahmen:latest
```

or in a `compose.yaml`:

```yaml
services:
  rahmen:
    image: ghcr.io/ultraschuppi/rahmen:latest
    network_mode: host
    restart: unless-stopped
    volumes:
      - /volume1/docker/rahmen:/data
```

- The container runs as user 1000: make the data folder writable for it
  (`sudo chown 1000:1000 /volume1/docker/rahmen`), or add `--user` with the folder's owner
  (`user: "1026:100"` in compose).
- Host networking matters: in a bridged network rahmen sees only the container's address, so it
  cannot find the frame or suggest its own address, and every visitor looks like one from the
  home network.
- Updates: pull the new image and recreate the container
  (`docker compose pull && docker compose up -d`); the update button in the web app says so
  instead of updating.
- Docker Desktop on Windows and Mac has no real host networking; use it there only to try
  things out.

## A NAS without containers

Start the program file at boot with the NAS's task scheduler, e.g.
`RAHMEN_DATA=/volume1/rahmen /volume1/rahmen/rahmen-linux-x86_64`.

## Windows or a Mac that stays on

Works for trying it out (`rahmen.exe` built with cargo listens on port 8765, allow it in the
firewall). For everyday use, something that does not sleep is better.

## After a move, and updates without systemd

Without systemd and outside a container, **Update now** in the web app replaces the program file
and exits; whatever started rahmen (e.g. the task scheduler) has to start it again.

After moving to another computer, a Samsung frame keeps asking the old address until you enter
the new one on the frame. **Settings › Frame app** shows the address to enter.
