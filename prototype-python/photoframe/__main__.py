"""python3 -m photoframe --data /srv/photoframe [--port 8765]"""
import argparse
import os

from .app import create_app


def main():
    ap = argparse.ArgumentParser(description="Photo frame server for the Samsung EM32DX e-paper panel")
    ap.add_argument("--data", default=os.environ.get("PHOTOFRAME_DATA", "./data"),
                    help="folder for photos, renders and the database (put it on the hard drive)")
    ap.add_argument("--host", default=os.environ.get("PHOTOFRAME_HOST", "0.0.0.0"))
    ap.add_argument("--port", type=int, default=int(os.environ.get("PHOTOFRAME_PORT", "8765")))
    ap.add_argument("--threads", type=int, default=4)
    args = ap.parse_args()
    app = create_app(args.data, password=os.environ.get("PHOTOFRAME_PASSWORD") or None)
    print(f"Photo frame: http://{args.host}:{args.port}/  data: {os.path.abspath(args.data)}", flush=True)
    try:
        from waitress import serve
    except ImportError:
        app.run(host=args.host, port=args.port, threaded=True)
    else:
        serve(app, host=args.host, port=args.port, threads=args.threads, channel_timeout=180)


if __name__ == "__main__":
    main()
