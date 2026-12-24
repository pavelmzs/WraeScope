#!/usr/bin/env python3
"""Дописывает в data/pack.bin уникальные вещи из tools/uniques_extra.json: те, которых нет в Exiled Exchange 2,
и те, у которых там имя с ошибкой (поле was). Русские имена взяты из repoe-fork/poe2, где их нет, стоит английское.
Повторный запуск ничего не меняет. build_data.py вызывает его сам.
"""
import json, os, re, struct, zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PACK = ROOT / "data/pack.bin"
ITEM, UNIQUE = 0, 1


def fnv(s):
    h = 0xCBF29CE484222325
    for b in s.encode("utf8"):
        h = (h ^ b) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return h


def norm(s):  # как в build_data.py и src/pack.rs
    s = " ".join(s.lower().replace("ё", "е").replace("\u00a0", " ").replace("−", "-").replace("’", "'").split())
    return re.sub(r"\+(?=[#\d])", "", s)


def read():
    """Части pack.bin: текст, шаблоны, имена, хвост (тиры и metadata) и четыре числа из заголовка."""
    raw = zlib.decompress(PACK.read_bytes()[4:], -15)
    size, n_match, n_item, n_tier, n_meta, conds = struct.unpack_from("<6I", raw, 4)
    text, at = bytearray(raw[28:28 + size]), 28 + size
    match, at = [struct.unpack_from("<QIiBBH", raw, at + i * 20) for i in range(n_match)], at + n_match * 20
    rows, tail = [struct.unpack_from("<QII", raw, at + i * 16) for i in range(n_item)], raw[at + n_item * 16:]
    return text, match, rows, tail, (n_tier, n_meta, conds)


def write(text, match, rows, tail, counts):
    n_tier, n_meta, conds = counts
    out = b"P2O2" + struct.pack("<6I", len(text), len(match), len(rows), n_tier, n_meta, conds) + bytes(text)
    out += b"".join(struct.pack("<QIiBBH", *m) for m in sorted(match))
    out += b"".join(struct.pack("<QII", *r) for r in sorted(rows)) + tail
    c = zlib.compressobj(9, zlib.DEFLATED, -15)
    tmp = PACK.with_name("pack.tmp")
    tmp.write_bytes(struct.pack("<I", len(out)) + c.compress(out) + c.flush())
    os.replace(tmp, PACK)


def run():
    text, match, rows, tail, counts = read()
    line = lambda off: text[off:text.index(b"\n", off)].decode("utf8").split("\t")
    find = lambda ns, name: next((off for h, off, k in rows if (h, k) == (fnv(norm(name)), ns)), None)
    done = 0
    for u in json.loads((ROOT / "tools/uniques_extra.json").read_text("utf8")):
        old = find(UNIQUE, u["en"])
        if old is not None and line(old)[0] == u["en"]:
            continue
        wrong = find(UNIQUE, u["was"]) if "was" in u else None
        if wrong is not None:  # запись хорошая, неверно только английское имя
            cols = [u["en"]] + line(wrong)[1:]
            # у вещи бывает несколько записей, по одной на основу
            rows = [r for r in rows if r[2] != UNIQUE or line(r[1])[0] != u["was"]]
        else:
            base = find(ITEM, u["base"])
            b = line(base) if base is not None else [u["base"], "", "", "", "", "0", "0", "0", "0"]
            cols = [u["en"], u["ru"], b[2], "", u["base"], *b[5:9]]
        off = len(text)
        text += ("\t".join(cols) + "\n").encode("utf8")
        # старое имя оставляем: оно могло попасть в сохранённые файлы
        rows += [(h, off, UNIQUE) for h in {fnv(norm(n)) for n in (cols[0], cols[1], u.get("was", cols[0]))}]
        done += 1
    if done:
        write(text, match, rows, tail, counts)
    print(f"уникальных вещей дописано или исправлено: {done}")


if __name__ == "__main__":
    run()
