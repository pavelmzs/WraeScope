#!/usr/bin/env python3
"""Собирает data/ritual.bin: образцы значков уникальных вещей и предзнаменований для окна ритуала.

  pip install pillow
  python tools/build_icons.py --ee <папка Exiled-Exchange-2> [--extra extra.json] [--cache icons]

Картинки берутся с сервера игры (web.poecdn.com) по адресам из items.ndjson Exiled Exchange 2.
У части вещей адреса там нет; их можно дать отдельным файлом: [["Siegebreaker", "https://…", 2, 1], …].

Формат, запись за записью: u8 w, u8 h, u8 N (точек на клетку), 3 байта оттенка, u8 длина, имя,
w*N * h*N байт, в каждом 5 бит яркости и 3 бита непрозрачности. У вещей в одну клетку следом ещё N*N байт
цвета: по 4 бита на красный и синий минус яркость. Всё сжато deflate.
Читает src/icons.rs, менять только вместе.
"""
import argparse, hashlib, json, sys, urllib.request, zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
a = argparse.ArgumentParser(description=__doc__.split("\n")[0])
a.add_argument("--ee", required=True)
a.add_argument("--extra", type=Path)
a.add_argument("--cache", type=Path, default=ROOT / "icons-cache")
a = a.parse_args()

items = {}  # (адрес картинки) -> имя, размер
known = set()
for line in open(Path(a.ee) / "renderer/public/data/en/items.ndjson", encoding="utf8"):
    i = json.loads(line) if line.strip() else {}
    omen = (i.get("craftable") or {}).get("category") == "Omen" and i.get("refName", "").startswith("Omen of")
    if "refName" in i and (i["namespace"] == "UNIQUE" or omen) and i.get("icon", "").startswith("http") and i["refName"] != "INCOMPLETE":
        items.setdefault((i["refName"], i["icon"]), (i["w"], i["h"]))
        known.add(i["refName"])
for name, url, w, h in json.loads(a.extra.read_text("utf8")) if a.extra else []:
    if name not in known:
        items.setdefault((name, url), (w, h))
a.cache.mkdir(exist_ok=True)


def picture(url):
    f = a.cache / (hashlib.sha1(url.encode()).hexdigest() + ".png")
    if not f.exists():
        r = urllib.request.Request(url, headers={"User-Agent": "WraeScope build"})
        f.write_bytes(urllib.request.urlopen(r, timeout=30).read())
    return Image.open(f).convert("RGBA")


def sample(job):
    (name, url), (w, h) = job
    im = picture(url)
    N = 24 if w * h == 1 else 12  # мелким значкам нужна подробность: предзнаменования очень похожи
    size = (w * N, h * N)
    # картинка бывает уже или ниже своего места в сетке: игра её не растягивает, а ставит посередине
    k = min(w / im.width, h / im.height)
    full = Image.new("RGBA", (round(w / k), round(h / k)))
    full.paste(im, ((full.width - im.width) // 2, (full.height - im.height) // 2))
    im = full.resize(size, Image.BOX if full.width >= size[0] else Image.BILINEAR)
    px, rgb, body, hue = im.tobytes(), [0, 0, 0], bytearray(), bytearray()
    shade = lambda c, l: max(0, min(15, round((c - l) / 255 * 10) + 8))
    for r, g, b, al in zip(*[iter(px)] * 4):
        body.append(round((0.3 * r + 0.59 * g + 0.11 * b) / 255 * 31) << 3 | round(al / 255 * 7))
        l = 0.3 * r + 0.59 * g + 0.11 * b
        hue.append(shade(r, l) << 4 | shade(b, l) if al > 18 else 0x88)
        if al > 229:
            rgb = [rgb[0] + r, rgb[1] + g, rgb[2] + b]
    light = max(0.3 * rgb[0] + 0.59 * rgb[1] + 0.11 * rgb[2], 1e-3)
    tint = bytes(max(0, min(255, round((c / light - 1) * 64 + 128))) for c in rgb)
    n = name.encode("utf8")
    return bytes([w, h, N]) + tint + bytes([len(n)]) + n + bytes(body) + (bytes(hue) if w * h == 1 else b"")


with ThreadPoolExecutor(6) as pool:
    rows = list(pool.map(sample, sorted(items.items())))
z = zlib.compressobj(9, zlib.DEFLATED, -15)
out = z.compress(b"".join(rows)) + z.flush()
(ROOT / "data/ritual.bin").write_bytes(out)
print(f"значков {len(rows)}, вещей {len({k[0] for k in items})}, {len(out) >> 10} КБ")
