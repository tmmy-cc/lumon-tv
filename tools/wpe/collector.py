"""Serves a directory over HTTP and appends every POST to /telemetry to a log file, one line each.

Usage: collector.py <web root> <log file> [port]
"""
import functools
import http.server
import sys
import time

root, log_path = sys.argv[1], sys.argv[2]
port = int(sys.argv[3]) if len(sys.argv) > 3 else 8099


class Handler(http.server.SimpleHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode("utf-8", "replace")
        with open(log_path, "a") as log:
            log.write("%s %s\n" % (time.strftime("%H:%M:%S"), body))
        self.send_response(204)
        self.end_headers()

    def log_message(self, *args):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", port), functools.partial(Handler, directory=root)).serve_forever()
