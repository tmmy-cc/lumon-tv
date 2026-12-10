#!/usr/bin/env python3
"""A stand-in for Jellyfin and OMDb to run the server and the UI without either.

Jellyfin answers on 127.0.0.1:18096 with the items of ui/fixtures/library.json (each with media tracks, a
provider id and for the series three episodes) and the images of ui/public/art. OMDb answers on 127.0.0.1:18097
with a score for every title. Usage: tools/mock-services.py [--print-ids]
"""
import json, os, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIBRARY = json.load(open(os.path.join(ROOT, "ui/fixtures/library.json")))
ART = os.path.join(ROOT, "ui/public/art")
KEY = "MOCKKEY"

def streams(item):
    badges = item["badges"]
    video = {"Type": "Video", "Codec": "hevc", "Width": 3840 if "4K" in badges else 1920, "Height": 2160 if "4K" in badges else 1080,
             "VideoRangeType": "DOVIWithHDR10" if "DOLBY VISION" in badges else ("HDR10Plus" if "HDR10+" in badges else "SDR"), "DvProfile": 8}
    atmos = "ATMOS" in badges
    audio = [{"Type": "Audio", "Codec": "eac3", "Language": "eng", "Channels": 6, "IsDefault": True, "DisplayTitle": "English - Dolby Digital+ - 5.1",
              "AudioSpatialFormat": "DolbyAtmos" if atmos else "None"},
             {"Type": "Audio", "Codec": "ac3", "Language": "ger", "Channels": 6, "DisplayTitle": "German - Dolby Digital - 5.1"}]
    subs = [{"Type": "Subtitle", "Codec": "subrip", "Language": "ger", "IsForced": True}, {"Type": "Subtitle", "Codec": "subrip", "Language": "eng", "Title": "English SDH"}]
    return [video] + audio + subs

def imdb_id(item):
    return "tt%07d" % (int(item["id"].replace("-", "")[:8], 16) % 9000000 + 1000000)

def api_item(item):
    out = {"Id": item["id"].upper(), "Type": item["kind"].capitalize(), "Name": item["title"], "ProductionYear": item["year"], "CommunityRating": item["rating"],
           "RunTimeTicks": (item["runtimeMin"] or 0) * 600000000, "Genres": item["genres"], "Overview": item["plot"],
           "DateLastSaved": "2026-12-01T10:00:00.0000000Z", "ProviderIds": {"Imdb": imdb_id(item)}, "OfficialRating": "PG-13",
           "MediaStreams": streams(item) if item["kind"] == "movie" else []}
    if item["kind"] == "movie" and item["title"].startswith("Top Gun"):
        out["CriticRating"] = 96
    return out

def episodes(series):
    names = ["Hades", "Weltengebärerin", "Träume jenseits aller Zeit"]
    return [{"Id": "%s-e%d" % (series["id"][:30], n + 1), "Type": "Episode", "Name": name, "SeriesId": series["id"], "ParentIndexNumber": 1, "IndexNumber": n + 1,
             "RunTimeTicks": int(3600 * 10**7 * (1 + n * 0.01)), "PremiereDate": "2026-11-%02dT00:00:00.0000000Z" % (24 + n), "MediaStreams": streams({"badges": ["4K", "DOLBY VISION", "ATMOS"]})}
            for n, name in enumerate(names)]

def page(items):
    return {"Items": items, "TotalRecordCount": len(items)}

class Jellyfin(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, body, kind="application/json", status=200):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
    def do_GET(self):
        u = urlparse(self.path); q = parse_qs(u.query); parts = u.path.strip("/").split("/")
        if parts[0] == "Items" and len(parts) == 1:
            return self.send(page([api_item(i) for i in LIBRARY]))
        if parts[0] == "UserItems" and parts[1] == "Resume":
            return self.send(page([dict(api_item(i), UserData={"PlayedPercentage": 40.0 + n}) for n, i in enumerate(LIBRARY[:3])]))
        if parts[0] == "Shows" and parts[2] == "Episodes":
            series = next((i for i in LIBRARY if i["id"] == parts[1].lower()), None)
            return self.send(page(episodes(series))) if series else self.send({}, status=404)
        if parts[0] == "Users" and len(parts) == 4:
            item = next((i for i in LIBRARY if i["id"] == parts[3].lower()), None)
            return self.send(api_item(item)) if item else self.send({}, status=404)
        if parts[0] == "Items" and len(parts) == 4 and parts[2] == "Images":
            ident = parts[1].lower()
            if ident not in [i["id"] for i in LIBRARY]:
                ident = ident.rsplit("-e", 1)[0]  # an episode shows the art of its series
            name = {"Primary": "poster.jpg", "Backdrop": "backdrop.jpg", "Thumb": "card.jpg", "Logo": "logo.png"}.get(parts[3])
            path = os.path.join(ART, ident, name or "")
            if name and os.path.exists(path) and not (parts[3] == "Thumb"):
                return self.send(open(path, "rb").read(), "image/png" if name.endswith("png") else "image/jpeg")
            return self.send(b"", status=404)
        self.send({}, status=404)

class Omdb(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        q = parse_qs(urlparse(self.path).query)
        if q.get("apikey", [""])[0] != KEY:
            body = {"Response": "False", "Error": "Invalid API key!"}
        else:
            n = int(q["i"][0][2:] or 0)
            body = {"Response": "True", "imdbRating": "%.1f" % (6 + n % 35 / 10), "Metascore": str(40 + n % 55),
                    "Ratings": [{"Source": "Rotten Tomatoes", "Value": "%d%%" % (30 + n % 70)}]}
        data = json.dumps(body).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)

if __name__ == "__main__":
    if "--print-ids" in sys.argv:
        print("\n".join(i["id"] for i in LIBRARY)); sys.exit()
    for port, handler in ((18096, Jellyfin), (18097, Omdb)):
        threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever, daemon=True).start()
    print("mock Jellyfin on :18096, mock OMDb on :18097 (key %s)" % KEY, flush=True)
    threading.Event().wait()
