"""Serve a directory on a free loopback port; the first stdout line, ``ready PORT``, says it is listening."""

import functools
import http.server
import sys

handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
print(f"ready {server.server_address[1]}", flush=True)
server.serve_forever()
