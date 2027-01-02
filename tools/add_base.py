#!/usr/bin/env python3
"""Дописывает в data/pack.bin то, чего ещё нет в Exiled Exchange 2, из tools/base_extra.json:
  items    новые вещи и новые имена старых: русское имя и код товара биржи берутся отсюда;
  stats    новые свойства trade2;
  phrases  новые слова игры (text) для свойств, которые в базе уже есть под английским текстом as.
Русские слова взяты из repoe-fork/poe2, коды из trade2. Повторный запуск ничего не меняет.
build_data.py вызывает его сам.
"""
import json, re, struct

from add_uniques import ROOT, fnv, norm, read, write

ITEM, UNIQUE, GEM = 0, 1, 2
FLIP, FIXED = 1, 2  # биты шаблона: знак перевёрнут; число прямо в шаблоне
CYR = re.compile("[а-яё]", re.I)
key = lambda s: fnv(norm(s.replace("\n", " ")))


def run():
    text, match, rows, tail, counts = read()
    was = (len(match), len(rows))
    extra = json.loads((ROOT / "tools/base_extra.json").read_text("utf8"))
    line = lambda off: text[off:text.index(b"\n", off)].decode("utf8").split("\t")

    seen = {}
    pos = 0
    while pos < len(text):
        end = text.index(b"\n", pos) + 1
        seen.setdefault(bytes(text[pos:end]), pos)
        pos = end

    def put(*cols):
        raw_line = ("\t".join(str(c).replace("\t", " ").replace("\n", "\\n") for c in cols) + "\n").encode("utf8")
        if raw_line in seen:
            return seen[raw_line]
        off = len(text)
        text.extend(raw_line)
        seen[raw_line] = off
        return off

    # ---------------------------------------------------------------- вещи
    byname = {}
    for _, off, ns in rows:
        if ns != UNIQUE:
            byname.setdefault(line(off)[0], set()).add((off, ns))
    fresh = 0
    for i in extra["items"]:
        olds = sorted(byname.get(i["en"], ()), key=lambda x: (line(x[0])[2] == "QuestItem", x))
        ns = olds[0][1] if olds else GEM if i.get("gem") else ITEM
        if olds:  # у предмета для задания бывает то же имя, остаётся одна запись: та, что продаётся
            cols = line(olds[0][0])
            cols[1], cols[3] = i["ru"], i.get("tag", cols[3])
            if len(olds) == 1 and cols == line(olds[0][0]):
                continue
        else:
            like = line(min(byname[i["like"]])[0]) if "like" in i else [""] * 5 + ["0"]
            cols = [i["en"], i["ru"], i["category"], i.get("tag", ""), "", like[5], *i.get("armour", [0, 0, 0])]
        off = put(*cols)
        # прежние имена и коды ведут туда же: они могли остаться в сохранённых файлах и у цен сайта
        rows = {(h, *((off, ns) if (o, n) in olds else (o, n))) for h, o, n in rows}
        names = [i["en"], i["ru"]] + (["tag:" + cols[3]] if cols[3] else [])
        rows |= {(key(n), off, ns) for n in names}
        byname[i["en"]] = {(off, ns)}
        fresh += 1

    # ---------------------------------------------------------------- свойства
    known = {line(m[1])[3]: m[1] for m in match}
    new = 0
    for s in extra["stats"]:
        if s["ids"] in known:
            continue
        off = known[s["ids"]] = put(1, s["en"], s["ru"], s["ids"])
        forms = {key(s["en"]): (0, 0), key(s["ru"]): (0, 0)}
        for p in s.get("also", []):
            forms.setdefault(key(p["text"]), (p.get("value", 0), FLIP * p.get("flip", False) | FIXED * ("value" in p)))
        match += [(h, off, v, f, 0, 0) for h, (v, f) in forms.items()]
        new += 1

    # ---------------------------------------------------------------- слова
    have, words = {}, 0
    for m in match:
        have.setdefault(m[0], []).append(m)
    better = {}  # свойства без русского названия или с испорченным: теперь оно есть
    for p in extra["phrases"]:
        h, src = key(p["text"]), have.get(key(p["as"]))
        if h in have:
            continue
        if not src:
            raise SystemExit(f"base_extra.json: в базе нет свойства «{p['as']}»")
        have[h] = []
        for _, off, v, f, cond, z in src:
            f ^= FLIP * p.get("flip", False)
            if "value" in p:
                v, f = p["value"], f | FIXED
            have[h].append((h, off, v, f, cond, z))
            st = line(off)
            if CYR.search(p["text"]) and not f & FLIP and "value" not in p and (st[1] == st[2] or "|" in st[2]) and st[1].count("#") == p["text"].count("#"):
                better.setdefault(off, p["text"])
        match += have[h]
        words += 1
    for off, ru in better.items():
        st = line(off)
        at = put(st[0], st[1], ru, st[3])
        match = [(m[0], at, *m[2:]) if m[1] == off else m for m in match]

    # ---------------------------------------------------------------- metadata -> имя (для почасовой биржи GGG)
    n_tier, n_meta, conds = counts
    tier_bytes = tail[:n_tier * 16]
    meta_bytes = tail[n_tier * 16:]
    assert len(meta_bytes) == n_meta * 16, f"неожиданный хвост pack.bin после meta: {len(meta_bytes)} != {n_meta * 16}"
    meta = {h: off for h, off, _ in (struct.unpack_from("<QII", meta_bytes, i * 16) for i in range(n_meta))}
    meta_added = 0
    for k, name in sorted(extra.get("meta", {}).items()):
        h = fnv(k)
        cur = meta.get(h)
        if cur is not None and line(cur)[0] == name:
            continue
        meta[h] = put(name)
        meta_added += 1
    if meta_added:
        tail = tier_bytes + b"".join(struct.pack("<QII", h, off, 0) for h, off in sorted(meta.items()))
        counts = (n_tier, len(meta), conds)

    if (len(match), len(rows)) != was or fresh or meta_added:
        write(text, match, rows, tail, counts)
    print(f"дописано или исправлено: вещей {fresh}, свойств {new}, слов {words}, metadata {meta_added}")


if __name__ == "__main__":
    run()
