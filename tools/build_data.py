#!/usr/bin/env python3
"""Собирает data/pack.bin: всё, что нужно оверлею для распознавания предметов без интернета.

  python tools/build_data.py --check                          только проверить, всё ли на месте
  python tools/build_data.py                                  собрать, папки по умолчанию
  python tools/build_data.py --ee <папка> --site <папка>      собрать, папки указаны явно

Где скрипт ищет данные (берётся первое, что задано):
  EE2:   --ee,   переменная POE2_EE_DATA,   папка Exiled-Exchange-2 рядом с Cargo.toml
  сайт:  --site, переменная POE2_SITE_DATA, E:/PoE 2 Market/data
Старая запись с двумя путями подряд (сначала EE2, потом сайт) тоже работает.

Источники:
  * сайт Wraeclast Market: mods.json, bases.json, trade2_stats.json, cache_metadata.json
  * Exiled Exchange 2 (MIT): ru/en stats.ndjson и items.ndjson, шаблоны строк игры и ID trade2

Формат (little endian), всё отсортировано заранее, поэтому при запуске ничего не считается:
  "P2O2" | u32 text_len | u32 n_match | u32 n_item | u32 n_tier | u32 n_meta
  text                    строки "a\\tb\\tc\\n", на них ссылаются смещения
  match[n]  u64 hash, u32 off, i32 option, u8 negate, u8 cond, u16 _   (шаблон строки -> стат)
  item[n]   u64 hash, u32 off, u32 ns                                  (имя -> предмет)
  tier[n]   u64 hash(tagset|stat), u32 off, u32 _
  meta[n]   u64 hash(Metadata/...), u32 off, u32 _
"""
import argparse, collections, json, os, re, shutil, struct, sys, time, zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "data" / "pack.bin"
OLD = OUT.with_name("pack.old.bin")
EE_FILES = ["ru/stats.ndjson", "en/stats.ndjson", "ru/items.ndjson", "en/items.ndjson"]
SITE_FILES = ["craft_seed/mods.json", "craft_seed/bases.json", "craft_seed/trade2_stats.json", "cache_metadata.json"]

for stream in (sys.stdout, sys.stderr):  # чтобы русский текст не ронял скрипт в старой консоли Windows
    stream.reconfigure(errors="replace")


def fail(msg):
    sys.exit(f"ОШИБКА: {msg}\n\nФайл data/pack.bin не изменён.")


def read(p, parse):
    try:
        with open(p, encoding="utf8") as f:
            return parse(f)
    except (OSError, ValueError) as e:  # сюда же попадают битый JSON и не та кодировка
        fail(f"не удалось прочитать {p}\n  {e}\nСкорее всего, файл скачан не полностью. Обнови его и запусти скрипт снова.")


nd = lambda p: read(p, lambda f: [json.loads(l) for l in f if l.strip()])
js = lambda p: read(p, json.load)


def sources():
    a = argparse.ArgumentParser(description="Собирает data/pack.bin из данных Exiled Exchange 2 и сайта Wraeclast Market.")
    a.add_argument("paths", nargs="*", metavar="папка", help="старая запись: папка EE2, затем папка сайта")
    a.add_argument("--ee", help="Exiled-Exchange-2 или её renderer/public/data (иначе POE2_EE_DATA)")
    a.add_argument("--site", help="папка data сайта Wraeclast Market (иначе POE2_SITE_DATA)")
    a.add_argument("--check", action="store_true", help="только проверить, что все файлы на месте")
    a = a.parse_args()
    if len(a.paths) not in (0, 2):
        fail("без --ee и --site нужны ровно два пути: папка EE2 и папка сайта. Путь с пробелами бери в кавычки.")
    old = a.paths or [None, None]
    ee = Path(a.ee or old[0] or os.environ.get("POE2_EE_DATA") or ROOT / "Exiled-Exchange-2")
    site = Path(a.site or old[1] or os.environ.get("POE2_SITE_DATA") or "E:/PoE 2 Market/data")
    if (ee / "renderer/public/data").is_dir():  # указали корень репозитория
        ee = ee / "renderer/public/data"

    problems = []
    for name, folder, files, hint in (
        ("Exiled Exchange 2", ee, EE_FILES,
         "Скачай: git clone --depth 1 https://github.com/Kvan7/Exiled-Exchange-2\n  или укажи папку: --ee \"путь\""),
        ("сайта Wraeclast Market", site, SITE_FILES,
         "Это папка data проекта сайта, в оверлей она не входит. Укажи её: --site \"путь\"\n"
         "  или один раз задай переменную: setx POE2_SITE_DATA \"путь\" (и открой консоль заново)"),
    ):
        lost = [f for f in files if not (folder / f).is_file()]
        if not folder.is_dir():
            problems.append(f"нет папки с данными {name}: {folder}\n  {hint}")
        elif lost:
            problems.append(f"в папке с данными {name} не хватает файлов: {', '.join(lost)}\n  Папка: {folder}\n  {hint}")
        else:
            print(f"Данные {name}: {folder}")
            for f in files:
                p = folder / f
                print(f"  {time.strftime('%d.%m.%Y', time.localtime(p.stat().st_mtime))}  {p.stat().st_size >> 10:>6} КБ  {f}")
    if problems:
        fail("\n\n".join(problems))
    if a.check:
        print("Все файлы на месте. Содержимое не проверялось, data/pack.bin не изменён.")
        sys.exit()
    return ee, site


def counts(packed):
    """Число шаблонов, имён, тиров и metadata в готовом pack.bin."""
    return struct.unpack_from("<4I", zlib.decompress(packed[4:], -15), 8)


EE, SITE = sources()


def fnv(s: str) -> int:
    h = 0xCBF29CE484222325
    for b in s.encode("utf8"):
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def norm(s: str) -> str:
    """То же самое делает parser::norm в Rust. Менять только вместе."""
    s = s.lower().replace("ё", "е").replace("\u00a0", " ").replace("−", "-").replace("’", "'")
    s = " ".join(s.split())
    return re.sub(r"\+(?=[#\d])", "", s)


text = bytearray()
seen = {}


def put(*cols) -> int:
    line = "\t".join(str(c).replace("\t", " ").replace("\n", "\\n") for c in cols) + "\n"
    if line not in seen:
        seen[line] = len(text)
        text.extend(line.encode("utf8"))
    return seen[line]


# ---------------------------------------------------------------- статы
CONDS = ["", "ARMOUR", "WEAPON", "rune:Body Armour"]


def cond_id(c):
    if c is None:
        return 0
    if isinstance(c, dict):
        (k, v), = c.items()
        c = f"{k}:{v}"
    if c not in CONDS:
        CONDS.append(c)
    return CONDS.index(c)


ru, en = nd(EE / "ru/stats.ndjson"), nd(EE / "en/stats.ndjson")
match = {}


def flat(rows):
    for x in rows:
        if "resolve" in x:
            # «trivial-merge»: в этом языке у разных статов один текст. Местный вариант (local_) бывает
            # только на оружии и броне, по этому признаку их и различаем.
            tests = x["resolve"].get("test") or ["LOCAL" if str(s.get("id", "")).startswith("local_") else None for s in x["stats"]]
            for s, t in zip(x["stats"], tests):
                yield s, t
        else:
            yield x, None


def ids_of(s):
    return " ".join(i for v in (s["trade"].get("ids") or {}).values() for i in v)


ru_name = {}
for s, _ in flat(ru):
    if s.get("matchers"):
        ru_name.setdefault((s["ref"], ids_of(s)), s["matchers"][0]["string"].strip())

UP = re.compile(r"увелич|повыш|больш|усил|increased|\bmore\b", re.I)
DOWN = re.compile(r"уменьш|сниж|меньш|сокращ|ослаб|замедл|reduced|\bless\b|\bfewer\b", re.I)
trade_text = {}  # как стат называется на самом trade2: от этого зависит знак числа в поиске
for x in js(SITE / "craft_seed/trade2_stats.json"):
    if x["lang"] == "en" and x["explicit_id"] and " / " not in x["norm_text"]:
        trade_text.setdefault(x["explicit_id"], set()).add(x["norm_text"])


def direction(t):
    up, down = bool(UP.search(t)), bool(DOWN.search(t))
    return 0 if up == down else 1 if up else -1


fixed_sign = []


def flipped(s, m):
    """Нужно ли менять знак числа для поиска.
    Верим словам: «уменьшение» против «increased» на trade2 — знак обратный, одинаковые — прямой.
    Пометки negate/inverted в данных бывают ошибочны, они нужны, только если слов нет."""
    marks = bool(m.get("negate")) != bool(s["trade"].get("inverted"))
    ids = (s["trade"].get("ids") or {}).get("explicit") or [""]
    names = trade_text.get(ids[0]) or set()
    site = direction(next(iter(names))) if len(names) == 1 else direction(s["ref"])
    here = direction(m["string"])
    if not site or not here:
        return marks
    if (site != here) != marks:
        fixed_sign.append(m["string"])
    return site != here


for rows in (en, ru):
    for s, t in flat(rows):
        ids = ids_of(s)
        if not ids:
            continue
        off = put(s.get("better", 1), s["ref"], ru_name.get((s["ref"], ids), s["ref"]), ids)
        for m in s.get("matchers", []):
            for txt in {m["string"], m.get("advanced") or m["string"]}:
                h = fnv(norm(txt.replace("\n", " ")))
                key = (h, off, cond_id(t))
                val = m.get("value")
                # бит 0: знак перевёрнут; бит 1: value это само число стата («дополнительный снаряд» = 1), а не номер варианта
                flags = (1 if flipped(s, m) else 0) | (2 if val is not None and not s["trade"].get("option") else 0)
                match.setdefault(key, (int(val or 0), flags))

have = {k[0] for k in match}
extra = 0
names = collections.defaultdict(dict)
site_stats = js(SITE / "craft_seed/trade2_stats.json")
for x in site_stats:
    names[x["explicit_id"] or x["implicit_id"]][x["lang"]] = x["norm_text"]
for x in site_stats:  # чего нет в шаблонах, берём из базы сайта
    h = fnv(norm(x["norm_text"]))
    if h in have:
        continue
    ids = " ".join(v for v in (x["explicit_id"], x["implicit_id"], x["fractured_id"], x["desecrated_id"]) if v)
    if not ids:
        continue
    n = names[x["explicit_id"] or x["implicit_id"]]
    match[(h, put(1, n.get("en", x["norm_text"]), n.get("ru", x["norm_text"]), ids), 0)] = (0, 0)
    extra += 1

# ---------------------------------------------------------------- тиры
mods, bases = js(SITE / "craft_seed/mods.json"), js(SITE / "craft_seed/bases.json")
NUM = re.compile(r"\(([+-]?\d+(?:\.\d+)?)-([+-]?\d+(?:\.\d+)?)\)|([+-]?\d+(?:\.\d+)?)")
weight_tags = {t for m in mods for t, _ in m["spawn_weights"]}


def shown_range(txt):
    lo, hi = [], []
    for a, b, c in NUM.findall(txt):
        lo.append(float(a or c)); hi.append(float(b or c))
    if not lo or len(lo) > 2:
        return None
    return sum(lo) / len(lo), sum(hi) / len(hi)


pool = []
for m in mods:
    if m["domain"] != "item" or m["generation_type"] not in ("prefix", "suffix") or not m["is_active"]:
        continue
    sid = (m.get("trade_stat_ids") or {}).get("explicit")
    if not sid or " / " in m["stat_text"] or "\n" in m["stat_text"]:
        continue
    r = shown_range(m["stat_text"])
    if r and "reduced" not in m["stat_text"]:
        pool.append((sid.split(".", 1)[1], m["mod_group"], m["spawn_weights"], r))

tagsets, tier = {}, {}
base_tags = {}
for b in bases:
    tags = tuple(sorted(set(b["tags"]) & weight_tags))
    if b["name"] not in base_tags or len(tags) > len(base_tags[b["name"]]):
        base_tags[b["name"]] = tags
for tags in sorted(set(base_tags.values())):
    i = tagsets[tags] = len(tagsets) + 1
    groups = collections.defaultdict(list)
    for sid, grp, sw, r in pool:
        w = next((w for t, w in sw if t in tags or t == "default"), 0)
        if w > 0:
            groups[sid, grp].append(r)
    best = {}
    for (sid, _), rs in groups.items():
        rs = sorted(set(rs), key=lambda r: -r[1])
        if sid not in best or rs[0][1] > best[sid][0][1]:
            best[sid] = rs
    for sid, rs in best.items():
        tier[fnv(f"{i}|{sid}")] = put(" ".join(f"{a:g}:{b:g}" for a, b in rs))

# ---------------------------------------------------------------- предметы
NS = {"ITEM": 0, "UNIQUE": 1, "GEM": 2}
ru_i, en_i = nd(EE / "ru/items.ndjson"), nd(EE / "en/items.ndjson")
item = {}
bad = lambda x: "refName" not in x or x["refName"].startswith("[DNT")
cat = {x["refName"]: (x.get("craftable") or {}).get("category", "") for x in en_i if not bad(x) and x["namespace"] != "UNIQUE"}
site_ru = {b["name"]: b["name_ru"] for b in bases if b.get("name_ru")}
known = set()


def add_item(ns, ref, name, category, tag="", ubase="", armour=None):
    a = armour or {}
    top = lambda k: (a.get(k) or [0, 0])[-1]
    off = put(ref, name, category, tag, ubase, tagsets.get(base_tags.get(ubase or ref, None), 0), top("ar"), top("ev"), top("es"))
    known.add((ns, ref))
    for n in (ref, name):
        item.setdefault((fnv(norm(n)), NS[ns], off), None)
    if tag:  # по короткому имени с trade2: "tag:divine"
        item.setdefault((fnv(norm("tag:" + tag)), NS[ns], off), None)


for x in ru_i:
    if bad(x):
        continue
    ub = (x.get("unique") or {}).get("base", "")
    c = cat.get(ub, "") if ub else (x.get("craftable") or {}).get("category", "")
    add_item(x["namespace"], x["refName"], x["name"], c, x.get("tradeTag", ""), ub, x.get("armour"))
for b in bases:
    if ("ITEM", b["name"]) not in known and "[DNT" not in b["name"]:
        p = b["properties"]
        arm = {k: [p.get(f) or 0] * 2 for k, f in (("ar", "armour"), ("ev", "evasion"), ("es", "energy_shield"))}
        arm = {k: [v[0] if not isinstance(v[0], dict) else v[0].get("max", 0)] for k, v in arm.items()}
        add_item("ITEM", b["name"], site_ru.get(b["name"], b["name"]), b["item_class"], armour=arm)

# ---------------------------------------------------------------- metadata -> имя (для почасовой биржи GGG)
meta = {}
for k, v in js(SITE / "cache_metadata.json")["by_meta"].items():
    meta[fnv(k)] = put(v["name"])
if (SITE / "item_names.json").is_file():
    known_en = {norm(ref) for _, ref in known}
    for k, name in js(SITE / "item_names.json").items():
        if not isinstance(name, str) or not name or k.startswith("Metadata/Items/Gem/"):
            continue
        if "[DNT" in name or "UNUSED" in name or name.startswith("Coming Soon"):
            continue
        if norm(name) in known_en or name.startswith("Thaumaturgic Flux (Level ") or fnv(k) in meta:
            meta[fnv(k)] = put(name)
for b in bases:
    meta.setdefault(fnv(b["id"]), put(b["name"]))

# ---------------------------------------------------------------- запись
put("CONDS", *CONDS)
conds_off = seen["\t".join(["CONDS", *CONDS]) + "\n"]
M = sorted((h, off, v[0], v[1], c) for (h, off, c), v in match.items())
I = sorted((h, off, ns) for (h, ns, off) in item)
T, K = sorted(tier.items()), sorted(meta.items())
raw = b"P2O2" + struct.pack("<6I", len(text), len(M), len(I), len(T), len(K), conds_off) + bytes(text)
raw += b"".join(struct.pack("<QIiBBH", h, o, v, n, c, 0) for h, o, v, n, c in M)
raw += b"".join(struct.pack("<QII", h, o, ns) for h, o, ns in I)
raw += b"".join(struct.pack("<QII", h, o, 0) for h, o in T + K)
c = zlib.compressobj(9, zlib.DEFLATED, -15)
packed = struct.pack("<I", len(raw)) + c.compress(raw) + c.flush()
new = counts(packed)
if 0 in new:
    fail(f"база получилась неполной (шаблонов {new[0]}, имён {new[1]}, тиров {new[2]}, metadata {new[3]}). Похоже, изменился формат данных.")
was = None
if OUT.exists():
    try:
        was = counts(OUT.read_bytes())
    except (zlib.error, struct.error):
        pass  # прежний файл повреждён, сравнивать не с чем
    shutil.copyfile(OUT, OLD)
tmp = OUT.with_name("pack.tmp")
tmp.write_bytes(packed)
os.replace(tmp, OUT)  # pack.bin меняется целиком, наполовину записанным он не бывает
import add_base  # новые вещи и слова игры, которых ещё нет в Exiled Exchange 2
add_base.run()
import add_uniques  # уники, которых в Exiled Exchange 2 нет или имя с ошибкой
add_uniques.run()
print(f"шаблонов {len(M)} (+{extra} из базы сайта), имён {len(I)}, тиров {len(T)}, наборов тегов {len(tagsets)}, conds {len(CONDS)}")
print(f"исправлен знак у {len(set(fixed_sign))} строк")
print(f"текст {len(text)>>10} КБ, всего {len(raw)>>10} КБ, сжато {OUT.stat().st_size>>10} КБ")
for name, a, b in zip(("шаблонов", "имён", "тиров", "metadata"), was or (), new):
    print(f"  {name}: было {a}, стало {b}" + ("   ВНИМАНИЕ: стало заметно меньше, проверь источники" if b < a * 0.9 else ""))
print(f"Готово: {OUT}" + (f"\nПрежняя база: {OLD.name}" if was else "") + "\nДальше запусти build.bat.")
