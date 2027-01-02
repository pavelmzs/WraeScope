use crate::{eval::*, meta::*, pack::*, parse::*, price::*, trade::*};
use std::time::{Duration, Instant};

fn samples(s: &'static str) -> Vec<(&'static str, &'static str)> {
    s.split("\n=====\n").map(|b| b.trim().split_once('\n').unwrap()).map(|(n, t)| (n.trim_start_matches('@'), t)).collect()
}
const EN: &str = include_str!("samples_en.txt");
const RU: &str = include_str!("samples_ru.txt");

fn check_unrevealed(pack: &Pack, text: &str, count: u8) -> Item {
    let it = parse(pack, text).unwrap();
    assert_eq!(it.unrevealed, count);
    let p = plan(pack, &it, 0.1, None);
    for level in 0..=2 {
        let q = p.query(&it, &Shop::default(), level);
        let mut seen = 0;
        for group in q["query"]["stats"].as_array().unwrap() {
            for f in group["filters"].as_array().unwrap() {
                assert_ne!(f["id"], "pseudo.pseudo_number_of_desecrated_mods");
                if f["id"] == "pseudo.pseudo_number_of_unrevealed_mods" {
                    assert_eq!(group["type"], "and");
                    assert_eq!(f["value"], serde_json::json!({"min": count}));
                    seen += 1;
                }
            }
        }
        assert_eq!(seen, usize::from(count > 0), "{q}");
    }
    it
}

#[test]
fn unrevealed_lot_shows_own_count_or_search_minimum() {
    use crate::lot::Lot;
    let jewel = Lot::read(&serde_json::json!({
        "veiledMods": [{"image":"a"}, {"image":"b"}, {"image":"c"}, {"image":"d"}, {"image":"e"}]
    }));
    assert_eq!(jewel.unrevealed_label(4).as_deref(), Some("5"));
    let partial = Lot::read(&serde_json::json!({
        "explicitMods": [{"flags":{"veiled":true}}, {"description":"Desecrated Suffix"}],
        "veiledMods": [{}, {}],
        "desecratedMods": [{"description":"+12 to Strength", "flags":{"desecrated":true}}]
    }));
    assert_eq!(partial.unrevealed_label(2).as_deref(), Some("2"));
    assert_eq!(partial.mods.len(), 1);
    assert_eq!(partial.mods[0].text, "+12 to Strength");
    let plain = Lot::read(&serde_json::json!({"desecratedMods": [{"description":"+12 to Strength"}]}));
    assert_eq!(plain.unrevealed_label(0), None);
    assert_eq!(Lot::default().unrevealed_label(4).as_deref(), Some("≥4"));
}

#[test]
fn unrevealed_heart_counts_and_excludes_unique_prices() {
    use crate::uniq::{estimate_unique, sight, Quote, QuoteV2, Quotes};
    let pack = Pack::load();
    let mut quotes = Quotes::default();
    let v2 = QuoteV2 { checked: 10000, snap_div: 300.0, total: 30, sellers: 10, clean: true, ..Default::default() };
    quotes.put("L", "Heart of the Well", Quote { low: 1.0, high: 1.0, when: 10000, v2: Some(v2), ..Default::default() });
    let mut found = crate::trade::Found::default();
    found.total = 6;
    found.list = (1..=6).map(|n| Listing { ex: Some(n as f32), amount: n as f32, currency: "exalted".into(), seller: n.to_string(), ..Default::default() }).collect();
    let ordinary = parse(&pack, "Item Class: Jewels\nRarity: Unique\nHeart of the Well\nDiamond\n--------\nItem Level: 73\n").unwrap();
    let p = plan(&pack, &ordinary, 0.1, None);
    assert!(estimate_unique(&pack, &quotes, "L", &p, &ordinary, 300.0, 10100).is_some());
    assert!(sight(&p, &ordinary, &Shop::default(), &found, None).is_some());
    for source in [EN, RU] {
        let five = samples(source).into_iter().find(|(n, _)| *n == "HeartOfTheWell").unwrap().1;
        check_unrevealed(&pack, five, 5);
        let four = five[..five.rfind('{').unwrap()].replace("Veiled", "");
        let localized = four.replace("Desecrated Prefix", "Очернённый префикс").replace("Desecrated Suffix", "Очерненный суффикс");
        for text in [four, localized] {
            let it = check_unrevealed(&pack, &text, 4);
            assert_eq!(it.unique_en.as_deref(), Some("Heart of the Well"));
            assert!(!it.unidentified);
            let p = plan(&pack, &it, 0.1, None);
            assert!(estimate_unique(&pack, &quotes, "L", &p, &it, 300.0, 10100).is_none());
            assert!(sight(&p, &it, &Shop::default(), &found, None).is_none());
        }
    }
}

#[test]
fn unrevealed_partial_keeps_revealed_stats() {
    let pack = Pack::load();
    let base = "Item Class: Jewels\nRarity: Unique\nHeart of the Well\nDiamond\n--------\nItem Level: 80\n--------\n";
    let revealed = "{ Desecrated Unique Modifier }\n+12 to Strength\n{ Desecrated Unique Modifier }\n+15 to Dexterity\n";
    let pending = "{ Prefix Modifier \"\" }\nDesecrated Prefix\n{ Suffix Modifier \"\" }\nDesecrated Suffix\n";
    let partial = check_unrevealed(&pack, &format!("{base}{revealed}{pending}"), 2);
    let full = check_unrevealed(&pack, &format!("{base}{revealed}"), 0);
    let query = |it: &Item| plan(&pack, it, 0.1, None).query(it, &Shop::default(), 0);
    let q = query(&partial);
    let filters = q["query"]["stats"][0]["filters"].as_array().unwrap();
    assert_eq!(filters.iter().filter(|f| f["id"].as_str().unwrap().starts_with("explicit.")).count(), 2, "{q}");
    assert_eq!(query(&full)["query"]["stats"][0]["filters"][0]["id"], "pseudo.pseudo_total_attributes");
    check_unrevealed(&pack, &format!("{base}Desecrated Prefix\nDesecrated Suffix\n"), 2);
}

fn draw(pl: &Plan) {
    for r in &pl.rows {
        let t = r.tier.map_or(String::new(), |t| format!("{}{}", match r.suffix { Some(true) => "S", Some(false) => "P", _ => "T" }, t.0));
        println!("  {} {:<4}{:>5} {:<9} {:>7} {:>7}  {} {}{}", if r.on { "███" } else if r.hidden { " ? " } else { "   " }, t, if r.score >= 0.0 { format!("{:.1}", r.score / 10.0) } else { "".into() }, format!("{:?}", r.sect), r.min.map_or("".into(), num), r.max.map_or("".into(), num), r.text, r.val, if r.merged { "  (учтён)" } else { "" });
    }
}

fn show(p: &Pack, n: &str, t: &str) {
    let it = parse(p, t).unwrap();
    let pl = plan(p, &it, 0.1, None);
    println!("\n== {n}: {:?} «{}» / {} [{}]", it.rarity, it.name, it.base_en, it.category);
    draw(&pl);
    println!("  {}", pl.query(&it, &Shop::default(), 0));
}

#[test]
fn print_all() {
    let p = Pack::load();
    for (n, t) in samples(EN) { show(&p, n, t) }
    for (n, t) in samples(RU) { show(&p, n, t) }
}

/// Русский и английский текст одного предмета дают одинаковый запрос.
#[test]
fn russian_equals_english() {
    let p = Pack::load();
    let mut bad = 0;
    for ((n, e), (_, r)) in samples(EN).into_iter().zip(samples(RU)) {
        let (a, b) = (parse(&p, e).unwrap(), parse(&p, r).unwrap());
        if n == "MetaSkillGem" { continue } // умения уже нет в игре, русского имени взять неоткуда
        let (qa, qb) = (plan(&p, &a, 0.1, None), plan(&p, &b, 0.1, None));
        if qa.query(&a, &Shop::default(), 0) != qb.query(&b, &Shop::default(), 0) || a.lines.len() != b.lines.len() {
            println!("{n}\n  en {} {}\n  ru {} {}", a.lines.len(), qa.query(&a, &Shop::default(), 0), b.lines.len(), qb.query(&b, &Shop::default(), 0));
            bad += 1;
        }
    }
    assert_eq!(bad, 0);
}

/// Каждая русская строка из базы распознаётся и ведёт на тот же стат.
#[test]
fn every_russian_template() {
    let p = Pack::load();
    let mut it = parse(&p, samples(RU)[0].1).unwrap();
    it.lines.clear();
    let (mut ok, mut miss, mut other) = (0, vec![], vec![]);
    for off in p.all_stats() {
        let s = p.stat_at(off);
        for lang in [s.ru, s.en] {
            if s.id("explicit").is_none() || lang.contains('\\') { continue }
            let mut n = 0;
            let line: String = lang.chars().map(|c| if c == '#' { n += 1; format!("{}(20-90)", 30 + n) } else { c.to_string() }).collect();
            let text = format!("Класс предмета: Кольца\nРедкость: Редкий\nПроверка\nКольцо с сапфиром\n--------\nУровень предмета: 80\n--------\n{{ Префикс \"Тест\" (Уровень: 2) — Урон }}\n{line}\n");
            let r = parse(&p, &text).unwrap();
            match r.lines.first().and_then(|l| l.found.as_ref()) {
                Some(f) if p.stat_at(f.off).id("explicit").is_some() => { if p.stat_at(f.off).ids == s.ids { ok += 1 } else { other.push(line) } }
                _ => miss.push(line),
            }
        }
    }
    miss.retain(|m| !m.starts_with("Grants Skill") && !m.starts_with("Дарует умение")); // это не аффикс, а строка умения
    println!("ok {ok}, другой вариант {}, мимо {}", other.len(), miss.len());
    assert!(miss.len() < 40, "не распознано: {miss:#?}");
    for m in other.iter().take(12) { println!("  другой: {m}") }
}

fn lots(v: &[(f32, &str)]) -> Vec<Listing> {
    v.iter().map(|(p, s)| Listing { ex: Some(*p), seller: s.to_string(), ..Default::default() }).collect()
}

#[test]
fn estimate_keeps_cheap_instant_buyouts() {
    // В PoE 2 мгновенный выкуп настоящий: дешёвые лоты не отбрасываются как «приманка».
    let e = estimate(&lots(&[(1.0, "a"), (45.0, "b"), (50.0, "c"), (50.0, "d"), (60.0, "e"), (70.0, "f")]), 40, 0).unwrap();
    assert_eq!((e.low, e.sellers), (23.0, 6), "{e:?}");
    // один продавец всё равно не может задать цену сам
    let e = estimate(&lots(&[(10.0, "a"), (10.0, "a"), (10.0, "a"), (30.0, "b"), (32.0, "c")]), 5, 0).unwrap();
    assert!(e.ex > 15.0, "{e:?}");
    // даже при 7 продавцах с 3 дешёвыми лотами цена не задирается до 365 ex
    let e = estimate(&lots(&[(1.0, "a"), (1.0, "b"), (30.0, "c"), (365.0, "d"), (365.0, "e"), (365.0, "f"), (365.0, "g")]), 7, 0).unwrap();
    assert!(e.ex < 50.0 && e.sellers == 7, "{e:?}");
    assert_eq!(estimate(&lots(&[(5.0, "a")]), 1, 0).unwrap().trust, 1);
    assert_eq!(estimate(&[], 0, 0), None);
}

#[test]
fn money_format() {
    assert_eq!(money(1234.6), "1235");
    assert_eq!(money(12.34), "12,3");
    assert_eq!(money(100.0), "100");
    assert_eq!(money(0.5), "0,5");
    assert_eq!(pretty(656.0, 328.0), ("2".into(), "div"));
    assert_eq!(unix("2026-12-24T00:00:00Z"), Some(1798070400));
}

#[test]
fn limiter_never_exceeds() {
    let t = Instant::now();
    let mut l = Limiter::new(&[(2, 10)]);
    l.hit(t);
    l.hit(t);
    assert!(l.wait(t) >= Duration::from_secs(10));
    assert_eq!(l.wait(t + Duration::from_secs(12)), Duration::ZERO);
    let r = Resp { status: 200, body: vec![], headers: vec![
        ("X-Rate-Limit-Rules".into(), "Ip".into()),
        ("X-Rate-Limit-Ip".into(), "5:10:60,15:60:300".into()),
        ("X-Rate-Limit-Ip-State".into(), "5:10:0,5:60:0".into())] };
    let mut l = Limiter::new(&[(2, 10)]);
    l.hit(t);
    l.learn(&r, t); // сервер считает, что было пять
    assert!(l.wait(t) >= Duration::from_secs(10));
    l.learn(&Resp { status: 429, headers: vec![("Retry-After".into(), "120".into())], body: vec![] }, t);
    assert!(l.wait(t).as_secs() == 120);
}

#[test]
fn market_from_site_and_cache() {
    let p = Pack::load();
    let m = Market::from_site(r#"{"league":"L","latest_epoch":1798059600,"items":[{"id":"x","name":"Divine Orb","category":"currency","icon":"","price_ex":327.77,"price_div":1.0,"total_vol_ex":1,"max_stock_ex":2},{"id":"y","name":"Chaos Orb","price_ex":13.85}]}"#.as_bytes()).unwrap();
    assert!(!m.fallback);
    assert_eq!(m.to_ex(&p, 2.0, "divine"), Some(655.54));
    assert_eq!(m.to_ex(&p, 3.0, "exalted"), Some(3.0));
    let c = Market::from_bytes(&m.to_bytes()).unwrap();
    assert_eq!((c.league.as_str(), c.epoch, c.len()), ("L", 1798059600, 3));
    assert_eq!(c.get("Divine Orb"), Some(327.77));
    assert!(Market::from_bytes(b"junk").is_none());
    // русская валюта из игры находит цену по английскому имени
    let it = parse(&p, "Класс предмета: Валюта\nРедкость: Валюта\nБожественная сфера\n--------\nРазмер стопки: 12/20\n--------\nСлучайным образом меняет числовые значения\n").unwrap();
    assert_eq!((it.base_en.as_str(), it.stack), ("Divine Orb", 12));
    assert_eq!(m.get(&it.base_en), Some(327.77));
}

#[test]
fn ggg_hour() {
    let Ok(raw) = std::fs::read(std::env::var("GGG_HOUR").unwrap_or_default()) else { return };
    let p = Pack::load();
    let m = Market::from_ggg(&p, &raw, "Conquerors of Wraeclast", 1797883200).unwrap();
    println!("товаров {} див {} хаос {} осквернение {:?}", m.len(), m.divine, m.chaos, m.get("Vaal Orb"));
    assert!(m.len() > 300 && m.divine > 50.0 && m.divine < 2000.0);
}

#[test]
fn ggg_fallback_maps_lesser_runes_and_sets_flag() {
    let p = Pack::load();
    assert_eq!(p.meta_name("Metadata/Items/SoulCores/RuneDexterityLesser"), Some("Lesser Adept Rune"));
    assert_eq!(p.meta_name("Metadata/Items/SoulCores/RuneColdLesser"), Some("Lesser Glacial Rune"));
    assert_eq!(p.meta_name("Metadata/Items/SoulCores/RuneOfTheAncients16"), Some("Rune of Liberation"));
    assert_eq!(p.meta_name("Metadata/Items/Currency/CurrencySetKalguuranSkillGemLevel6"), Some("Thaumaturgic Flux (Level 6)"));

    let raw = br#"{"markets":[
        {"league":"Conquerors of Wraeclast","volume_traded":{"Metadata/Items/Currency/CurrencyModValues":10,"Metadata/Items/Currency/CurrencyAddModToRare":3800}},
        {"league":"Conquerors of Wraeclast","volume_traded":{"Metadata/Items/SoulCores/RuneDexterityLesser":10,"Metadata/Items/Currency/CurrencyAddModToRare":78}},
        {"league":"Conquerors of Wraeclast","volume_traded":{"Metadata/Items/SoulCores/RuneColdLesser":10,"Metadata/Items/Currency/CurrencyAddModToRare":73}},
        {"league":"Conquerors of Wraeclast","volume_traded":{"Metadata/Items/Pinnacle/BurningMonolithKeyUber1":3,"Metadata/Items/Currency/CurrencyAddModToRare":300}},
        {"league":"Conquerors of Wraeclast","volume_traded":{"Metadata/Items/Pinnacle/PinnacleKeyUber1":3,"Metadata/Items/Currency/CurrencyAddModToRare":300}}
    ]}"#;
    // Лига матчится без учёта регистра; два алиаса одного имени суммируются (3 + 3 >= THIN_HOUR -> не thin).
    let m = Market::from_ggg(&p, raw, "conquerors of wraeclast", 1798567200).unwrap();
    assert!(m.fallback);
    assert!((m.get("Lesser Adept Rune").unwrap() - 7.8).abs() < 0.01);
    assert!((m.get("Lesser Glacial Rune").unwrap() - 7.3).abs() < 0.01);
    assert!((m.get("Primary Calamity Fragment").unwrap() - 100.0).abs() < 0.01);
    assert!(!m.thin("Primary Calamity Fragment"));

    // Кэш P2M1 сохраняет совместимость со Stable и читается обратно без флага fallback.
    let cached = Market::from_bytes(&m.to_bytes()).unwrap();
    assert!(!cached.fallback);
    assert!((cached.get("Lesser Adept Rune").unwrap() - 7.8).abs() < 0.01);
    assert!((cached.get("Lesser Glacial Rune").unwrap() - 7.3).abs() < 0.01);
}

const SWORDS: &str = include_str!("swords.json");
const SWORD: &str = include_str!("sword.txt");

/// Поддельный trade2: первые `empty` поисков пустые, лоты настоящие, `dead` адрес молчит.
struct Fake { log: std::cell::RefCell<Vec<(String, String)>>, empty: usize, dead: Option<&'static str> }
impl Fake {
    fn new(empty: usize) -> Self { Fake { log: Default::default(), empty, dead: None } }
}
impl Http for Fake {
    fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.log.borrow_mut().push((format!("{m} {h}{path}"), body.unwrap_or("").into()));
        if self.dead == Some(h) { return Err("Сервер молчит".into()) }
        let n = self.log.borrow().iter().filter(|x| x.0.starts_with("POST")).count();
        let v: serde_json::Value = serde_json::from_str(SWORDS).unwrap();
        let q = self.log.borrow().iter().rev().find(|x| x.0.starts_with("POST")).unwrap().1.clone();
        let b = if m == "POST" && n <= self.empty { r#"{"id":"E","complexity":4,"result":[],"total":0}"#.to_string() }
            else if m == "POST" { serde_json::json!({"id": "Q=1", "result": (0..50).map(|i| i.to_string()).collect::<Vec<_>>(), "total": 141}).to_string() }
            else { v[if q.contains("exalted") { "lo" } else if q.contains("1week") { "hi" } else { "exact" }].to_string() };
        Ok(Resp { status: 200, headers: vec![], body: b.into_bytes() })
    }
}

#[test]
fn search_flow() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let h = Fake::new(1);
    let f = Client::default().search(&h, "HC Test", &pl, &it, &Shop::default()).unwrap();
    let log = h.log.borrow();
    assert_eq!(log.len(), 4); // точный поиск, мягкий поиск, две страницы лотов
    assert_eq!(log[0].0, "POST www.pathofexile.com/api/trade2/search/poe2/HC%20Test");
    assert_eq!(log[2].0, "GET www.pathofexile.com/api/trade2/fetch/0,1,2,3,4,5,6,7,8,9?query=Q%3D1");
    assert_ne!(log[0].1, log[1].1);
    assert_eq!((f.relaxed, f.list.len(), f.total), (1, 20, 141));
    let l = &f.list[0];
    assert_eq!((l.amount, l.currency.as_str(), l.ilvl, l.dps), (3.0, "divine", 79, 692.83));
    assert!(l.stats.contains(&3035140377) && l.indexed > 1798000000);
}

/// Первый адрес молчит: поиск сам переходит на второй и дальше помнит его.
#[test]
fn second_address() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let h = Fake { dead: Some("www.pathofexile.com"), ..Fake::new(0) };
    let mut c = Client::default();
    let f = c.search(&h, "L", &plan(&p, &it, 0.1, None), &it, &Shop::default()).unwrap();
    assert_eq!(f.list.len(), 20);
    let log: Vec<String> = h.log.borrow().iter().map(|x| x.0.chars().take(40).collect()).collect();
    assert_eq!(log, ["POST www.pathofexile.com/api/trade2/sear", "POST pathofexile2.com/api/trade/search/p", "GET pathofexile2.com/api/trade/fetch/0,1", "GET pathofexile2.com/api/trade/fetch/10,"].map(String::from).to_vec());
}

/// Каждая строка списка важности — настоящий стат, иначе она молча не работала бы.
#[test]
fn affix_book_is_valid() {
    let p = Pack::load();
    let known: std::collections::HashSet<&str> = p.all_stats().iter().map(|o| p.stat_at(*o).en).collect();
    let lines = include_str!("../data/affixes.txt").lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit())).count();
    let book = crate::meta::book();
    assert!(lines > 90 && book.len() == lines);
    for (classes, en, w) in book {
        assert!(known.contains(en), "нет такого стата: {en}");
        assert!((0.05..=1.0).contains(w), "{en}");
        for c in classes.split(' ') {
            assert!(c.ends_with('*') || crate::meta::ALL.contains(&c), "нет такого класса: {c}");
        }
        assert_eq!(book.iter().filter(|b| b.0 == *classes && b.1 == *en).count(), 1, "дважды: {en}");
    }
}

/// Файл сайта дополняет своё: берётся только то, чего нет или что новее, и свежим он считается при любой версии игры.
#[test]
fn site_file_fills_the_gaps() {
    let now = 1_000_000;
    let site = "P2MARKET1\n\
        L\taccessory.ring\t999000\t0\t60\t40\t0.0\t0.0\t7:60:40,9:60:0\n\
        L\tweapon.bow\t999000\t0\t60\t40\t50.0\t200.5\t9:60:0\n\
        L\tjewel\t999000\t0\t0\t0\t0.0\t0.0\t\n\
        L\tweapon.claw\t9999000\t0\t60\t40\t50.0\t200.0\t9:60:0\n\
        L\tброкен\n";
    let own = |name: &str, when| Class { league: "L".into(), name: name.into(), when, game: 5, hi: 50, lo: 40, stats: vec![(1, 2, 3)], ..Default::default() };
    let mut st = Store::default();
    st.put(own("weapon.bow", 999_500));
    st.put(own("accessory.ring", 500_000));
    st.put(own("armour.boots", 500_000));
    assert_eq!(st.merge(Store::load(site), now), 1);
    let ring = st.get("L", "accessory.ring").unwrap();
    assert!(ring.when == 999_000 && ring.fresh(now, 77) && ring.lift(9).0 > 20.0);
    assert_eq!(st.get("L", "weapon.bow").unwrap().when, 999_500, "своё новее");
    assert!(st.get("L", "armour.boots").is_some() && st.get("L", "jewel").is_none() && st.get("L", "weapon.claw").is_none());
    assert_eq!(st.merge(Store::load("<html>502</html>"), now), 0);
}

/// Готовые данные рынка сохраняются и меняют оценку меча так, как просил игрок.
#[test]
fn market_decides_what_is_strong() {
    let p = Pack::load();
    let v: serde_json::Value = serde_json::from_str(SWORDS).unwrap();
    let hi: Vec<Listing> = read_all(v["hi"]["result"].as_array().unwrap());
    let lo: Vec<Listing> = read_all(v["lo"]["result"].as_array().unwrap());
    let mut m: std::collections::BTreeMap<u32, (u16, u16)> = Default::default();
    for (side, list) in [(true, &hi), (false, &lo)] {
        for l in list {
            for s in &l.stats {
                let e = m.entry(*s).or_default();
                if side { e.0 += 1 } else { e.1 += 1 }
            }
        }
    }
    let median = |l: &[Listing]| {
        let mut d: Vec<f32> = l.iter().map(|x| if x.dps > 0.0 { x.dps } else { x.defence }).filter(|v| *v > 0.0).collect();
        d.sort_by(f32::total_cmp);
        d.get(d.len() / 2).copied().unwrap_or(0.0)
    };
    let class = Class {
        league: "L".into(),
        name: "weapon.twosword".into(),
        when: 1000,
        game: 7,
        hi: hi.len() as u16,
        lo: lo.len() as u16,
        power: (median(&lo), median(&hi)),
        stats: m.into_iter().map(|(k, v)| (k, v.0, v.1)).collect(),
    };
    assert!(class.hi >= 10 && class.lo >= 10 && class.power.1 > class.power.0);
    let mut st = Store::default();
    st.put(class.clone());
    assert_eq!(Store::load(&st.save()).get("L", "weapon.twosword"), Some(&class));
    assert!(class.fresh(1000 + 86400, 7) && !class.fresh(1000 + 86400, 8) && !class.fresh(1000 + 5 * 86400, 7));

    let it = parse(&p, SWORD).unwrap();
    for (name, cl) in [("без рынка", None), ("с рынком", Some(&class))] {
        let mut pl = plan(&p, &it, 0.1, cl);
        println!("== {name}");
        draw(&pl);
        let find = |pl: &Plan, t: &str| pl.rows.iter().find(|r| r.text.contains(t)).unwrap().clone();
        assert!(find(&pl, "становятся вампирскими").on && find(&pl, "срабатывание Лужи крови").on && find(&pl, "уровню всех умений атак").on, "{name}");
        let stun = find(&pl, "накопление оглушения");
        assert_eq!((stun.min, stun.on), (Some(63.0), false));
        // порядок как в игре: префиксы раньше суффиксов
        let sect: Vec<Sect> = pl.rows.iter().map(|r| r.sect).collect();
        assert!(sect.windows(2).all(|w| w[0] <= w[1]));
        pl.range(Preset::Exact);
        assert_eq!(find(&pl, "накопление оглушения").min, Some(67.0));
    }
    let lev = plan(&p, &it, 0.1, Some(&class)).rows.iter().find(|r| r.text.contains("умений атак")).unwrap().lift.unwrap();
    assert_eq!(translate(&p, "+3 to Level of all Attack Skills"), "+3 к уровню всех умений атак");
    assert_eq!(translate(&p, "Adds 37 to 51 Physical Damage"), "Добавляет от 37 до 51 физического урона");
    assert_eq!(translate(&p, "нет такого"), "нет такого");
    assert!(lev > 3.0);
}

#[test]
fn shapes() {
    assert_eq!(shape("# to Level of all Attack Skills"), Shape::Level);
    assert_eq!(shape("Your Sand Disks are Vampiric"), Shape::Effect);
    assert_eq!(shape("Trigger Blood Pool when your Sand Disks expire"), Shape::Effect);
    assert_eq!(shape("#% increased Attack Speed"), Shape::Number);
    assert_eq!(stat_no("stat.crafted.stat_3035140377|5"), Some(3035140377));
}

#[test]
fn garbage_never_panics() {
    let p = Pack::load();
    for (_, t) in samples(EN).into_iter().chain(samples(RU)) {
        let c: Vec<char> = t.chars().collect();
        for cut in (0..c.len()).step_by(7) {
            for s in [c[..cut].iter().collect::<String>(), c[cut..].iter().collect()] {
                if let Ok(it) = parse(&p, &s) { plan(&p, &it, 0.1, None).query(&it, &Shop::default(), 1); }
                if let Ok(it) = parse(&p, &format!("Rarity: Rare\nX\n{s}")) { plan(&p, &it, 0.1, None).query(&it, &Shop::default(), 0); }
            }
        }
    }
    assert!(parse(&p, "просто текст").is_err() && parse(&p, "").is_err());
}

#[test]
fn sword_from_user() {
    let p = Pack::load();
    show(&p, "меч", SWORD);
}

/// Первые 9 цен — со скриншота PoE Overlay II (там ≈27,3 div, низ 9,79), остальные 8 на нём не видны и взяты с потолка:
/// на оценку они не влияют, потому что все дороже.
#[test]
fn estimate_like_reference() {
    let mk = |v: &[f32]| -> Vec<Listing> { v.iter().map(|x| Listing { ex: Some(*x), amount: *x, ..Default::default() }).collect() };
    let seen = [5.0, 10.0, 10.0, 15.0, 30.0, 85.0, 100.0, 190.0, 200.0, 200.0, 250.0, 300.0, 300.0, 400.0, 500.0, 600.0, 900.0];
    let e = estimate(&mk(&seen), 17, 0).unwrap();
    println!("оценка {} диапазон {}..{} надёжность {}", e.ex, e.low, e.high, e.trust);
    assert!((20.0..40.0).contains(&e.ex) && (9.0..11.0).contains(&e.low) && e.trust < 3);
    // все дешёвые лоты остаются в оценке (оффлайн мгновенный выкуп в PoE 2 настоящий)
    let e = estimate(&mk(&[1.0, 1.0, 10.0, 10.0, 11.0, 12.0, 12.0]), 7, 0).unwrap();
    assert!(e.ex < 10.0 && e.sellers == 7);
}

/// Наш разбор PNG против эталона из Pillow; битые файлы не роняют программу.
#[test]
fn png_formats() {
    macro_rules! same { ($($n:literal),*) => { $( {
        let d = include_bytes!(concat!("png/", $n, ".png"));
        let i = crate::png::decode(d).expect($n);
        assert_eq!((i.w, i.h), (40, 24));
        assert!(i.px == include_bytes!(concat!("png/", $n, ".raw")), $n);
        for cut in 0..d.len() {
            let _ = crate::png::decode(&d[..cut]);
        }
    } )* } }
    same!("rgba", "rgb", "gray", "la", "pal");
    assert!(crate::png::decode(b"<html>403</html>").is_none());
}

/// trade2 по сценарию: `fail` — что вернуть вместо ответа (0 — обрыв связи, иначе код).
struct Flaky { ok: Fake, fail: std::cell::Cell<Option<u32>>, tries: std::cell::Cell<usize> }
impl Flaky {
    fn new() -> Self { Flaky { ok: Fake::new(0), fail: Default::default(), tries: Default::default() } }
}
impl Http for Flaky {
    fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        self.tries.set(self.tries.get() + 1);
        match self.fail.get() {
            None => self.ok.send(m, h, path, body),
            Some(0) => Err("Нет связи".into()),
            Some(s) => Ok(Resp { status: s, headers: vec![], body: b"{}".to_vec() }),
        }
    }
}

/// Просроченный поиск не делает новых запросов, а уже сделанные остаются в учёте лимитов.
#[test]
fn late_search_stops_and_limits_stay() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let (h, mut c) = (Flaky::new(), Client::default());
    let go = |c: &mut Client| c.search(&h, "L", &pl, &it, &Shop::default());
    go(&mut c).unwrap();
    go(&mut c).unwrap();
    let n = h.tries.get();
    c.until = Some(Instant::now());
    assert!(go(&mut c).is_err());
    assert_eq!(h.tries.get(), n);
    c.until = None;
    go(&mut c).unwrap();
    assert!(h.tries.get() > n);
}

const SPARK: &str = "The Eternal Spark\nCrystal Focus";
/// «Вечная искра» с нужными числами. Разбросы — из настоящего предмета в samples_en.txt.
fn spark(es: u32, res: u32) -> String {
    let t = samples(EN).into_iter().find(|(_, t)| t.contains(SPARK)).unwrap().1;
    t.replace("56(50-70)%", &format!("{es}(50-70)%")).replace("+26(20-30)%", &format!("+{res}(20-30)%"))
}
fn unique_plan(p: &Pack, t: &str) -> (Item, Plan) {
    let it = parse(p, t).unwrap();
    let mut pl = plan(p, &it, 0.1, None);
    pl.range(Preset::Quick);
    (it, pl)
}
/// Отмеченные свойства без постоянных: те отмечены всегда.
fn picked(pl: &Plan) -> Vec<(f32, Option<f32>, Option<f32>)> {
    pl.rows.iter().filter(|r| r.on && !r.fixed && matches!(r.target, Target::Stat(_))).map(|r| (r.value.unwrap_or(0.0), r.min, r.max)).collect()
}

/// Уникальная вещь ищется по всем числам, у которых есть разброс, какими бы они ни выпали.
#[test]
fn unique_rolls_change_the_query() {
    let p = Pack::load();
    let (_, pl) = unique_plan(&p, &spark(56, 26));
    assert_eq!(picked(&pl), [(56.0, Some(54.0), None), (26.0, Some(25.0), None)]);

    let (it, mut pl) = unique_plan(&p, &spark(69, 30));
    // запас — десятая часть разброса: 69 − 2 и 30 − 1
    assert_eq!(picked(&pl), [(69.0, Some(67.0), None), (30.0, Some(29.0), None)]);
    let q = pl.query(&it, &Shop::default(), 0);
    assert_eq!(q["query"]["name"], "The Eternal Spark");
    assert_eq!(q["query"]["stats"][0]["filters"].as_array().unwrap().len(), 5);
    assert_eq!(pl.query(&it, &Shop::default(), 2)["query"]["stats"][0]["filters"], serde_json::json!([])); // запасной вариант — имя
    // постоянные числа (+5%, 40%) тоже отмечены, без запаса, а оценки не имеют
    let fixed: Vec<_> = pl.rows.iter().filter(|r| r.is_mod() && r.fixed).map(|r| (r.on, r.min, r.score)).collect();
    assert_eq!(fixed, [(true, Some(40.0), -1.0), (true, Some(5.0), -1.0), (true, Some(40.0), -1.0)]);

    pl.range(Preset::Wide);
    assert_eq!(picked(&pl), [(69.0, Some(65.0), None), (30.0, Some(28.0), None)]);
    pl.range(Preset::Exact);
    assert_eq!(picked(&pl), [(69.0, Some(69.0), None), (30.0, Some(30.0), None)]);

    // обычное Ctrl+C разброса не показывает, но отмечено всё равно всё
    let plain: String = spark(69, 30).replace("(50-70)", "").replace("(20-30)", "").lines().filter(|l| !l.starts_with('{')).map(|l| format!("{l}\n")).collect();
    let (it, pl) = unique_plan(&p, &plain);
    assert!(!it.detailed && pl.rows.iter().filter(|r| r.is_mod()).all(|r| r.on && !r.fixed));
    assert_eq!(picked(&pl).len(), 5);
}

/// Границы: свойства, где меньше — лучше; маленькие целые; число за пределами разброса после осквернения.
#[test]
fn unique_bounds() {
    let p = Pack::load();
    let ring = |l: &str| format!("Item Class: Rings\nRarity: Unique\nTest\nSapphire Ring\n--------\nItem Level: 80\n--------\n{{ Unique Modifier }}\n{l}\n");
    let one = |l: &str| picked(&unique_plan(&p, &ring(l)).1);
    assert_eq!(one("+3(1-3) to Level of all Attack Skills"), [(3.0, Some(3.0), None)]);
    assert_eq!(one("+1(1-3) to Level of all Attack Skills"), [(1.0, Some(1.0), None)]);
    assert_eq!(one("+35(20-30)% to Lightning Resistance"), [(35.0, Some(34.0), None)]);
    assert_eq!(one("+99(95-100) to maximum Life"), [(99.0, Some(99.0), None)]);
    assert_eq!(one("+100 to maximum Life"), []); // число постоянное: отмечено, но picked его не считает
    // меньше требований — лучше: на сайте это отрицательное число и граница «макс»
    assert_eq!(one("29(10-30)% reduced Attribute Requirements"), [(-29.0, None, Some(-27.0))]);
    assert_eq!(one("11(10-30)% reduced Attribute Requirements"), [(-11.0, None, Some(-10.0))]);
    // два одинаковых свойства складываются вместе с разбросом: 28+22 из 40..60
    assert_eq!(one("+28(20-30)% to Lightning Resistance\n{ Unique Modifier }\n+22(20-30)% to Lightning Resistance"), [(50.0, Some(48.0), None)]);
    assert_eq!(one("+29(20-30)% to Lightning Resistance\n{ Unique Modifier }\n+29(20-30)% to Lightning Resistance"), [(58.0, Some(56.0), None)]);
    // случайный суффикс: важно, что он вообще есть, даже со слабым числом
    let t = ring("+21(20-30)% to Lightning Resistance").replace("Unique Modifier", "Desecrated Suffix Modifier \"X\"");
    assert_eq!(picked(&unique_plan(&p, &t).1), [(21.0, Some(20.0), None)]);
}

/// Поддельный trade2 с настоящим отбором: лоты — (щит, сопротивление, цена), сервер применяет «мин» из запроса.
struct Shelf(Vec<(f32, f32, f32)>, std::cell::RefCell<Vec<String>>);
impl Http for Shelf {
    fn send(&self, m: &str, _: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        let b = if m == "POST" {
            self.1.borrow_mut().push(body.unwrap().into());
            let q: serde_json::Value = serde_json::from_str(body.unwrap()).unwrap();
            let s = &q["query"]["stats"][0];
            let f = s["filters"].as_array().unwrap();
            let need = s["value"]["min"].as_u64().unwrap_or(f.len() as u64) as usize;
            let mut hit: Vec<usize> = (0..self.0.len()).filter(|i| {
                let l = self.0[*i];
                f.iter().filter(|x| {
                    let v = if x["id"].as_str().unwrap().contains("1671376347") { l.1 } else { l.0 };
                    v as f64 >= x["value"]["min"].as_f64().unwrap()
                }).count() >= need
            }).collect();
            hit.sort_by(|a, b| self.0[*a].2.total_cmp(&self.0[*b].2));
            serde_json::json!({"id": "Q", "total": hit.len(), "result": hit.iter().map(|i| i.to_string()).collect::<Vec<_>>()})
        } else {
            let ids = path.split("/fetch/").nth(1).unwrap().split('?').next().unwrap();
            let r: Vec<_> = ids.split(',').map(|i| serde_json::json!({"listing": {"price": {"amount": self.0[i.parse::<usize>().unwrap()].2, "currency": "exalted"}, "account": {"name": i}}, "item": {}})).collect();
            serde_json::json!({"result": r})
        };
        Ok(Resp { status: 200, headers: vec![], body: b.to_string().into_bytes() })
    }
}
fn appraise(lots: &[(f32, f32, f32)], es: u32, res: u32) -> (Estimate, u8, usize) {
    let p = Pack::load();
    let (it, pl) = unique_plan(&p, &spark(es, res));
    let h = Shelf(lots.to_vec(), Default::default());
    let mut f = Client::default().search(&h, "L", &pl, &it, &Shop::default()).unwrap();
    f.list.iter_mut().for_each(|l| l.ex = Some(l.amount));
    let n = h.1.borrow().len();
    (estimate(&f.list, f.total, f.relaxed).unwrap(), f.relaxed, n)
}

#[test]
fn lucky_unique_costs_more() {
    let mut lots: Vec<(f32, f32, f32)> = (0..40).map(|i| (50.0 + (i % 10) as f32, 20.0 + (i % 7) as f32, 10.0 + i as f32 * 0.2)).collect();
    lots.extend((0..6).map(|i| (68.0, 30.0, 100.0 + i as f32 * 5.0)));
    let (plain, r0, n0) = appraise(&lots, 56, 26);
    let (lucky, r1, n1) = appraise(&lots, 69, 30);
    println!("обычный {plain:?}\nудачный {lucky:?}");
    assert_eq!((r0, n0, r1, n1), (0, 1, 0, 1));
    assert!(plain.ex < 20.0 && lucky.ex > 100.0);
}

#[test]
fn lucky_unique_fallback() {
    let base: Vec<(f32, f32, f32)> = (0..12).map(|i| (52.0, 22.0, 10.0 + i as f32 * 0.5)).collect();
    // похожих нет совсем: цена по имени, надёжность низкая
    let (e, relaxed, n) = appraise(&base, 69, 30);
    assert_eq!((relaxed, n, e.trust), (2, 3, 1));
    assert!(e.ex < 15.0);
    // обоих чисел сразу нет ни у кого, но одно из них есть у четырёх
    let mut some = base.clone();
    some.extend([(69.0, 21.0, 50.0), (68.0, 21.0, 55.0), (52.0, 30.0, 60.0), (52.0, 29.0, 65.0)]);
    let (e, relaxed, _) = appraise(&some, 69, 30);
    assert_eq!(relaxed, 1);
    assert!(e.ex >= 50.0);
    // нашёлся один похожий лот: он важнее дюжины худших, но надёжность низкая
    let mut one = base.clone();
    one.push((70.0, 30.0, 90.0));
    let (e, relaxed, n) = appraise(&one, 69, 30);
    assert_eq!((e.ex, relaxed, n, e.trust), (90.0, 0, 2, 1));
}

/// Mageblood: «ячейки оберегов» — свойство базы со своим кодом, а набор наследий случаен.
#[test]
fn unique_implicit_and_variants() {
    let p = Pack::load();
    let t = samples(EN).into_iter().find(|(n, _)| *n == "Mageblood").unwrap().1;
    let (it, pl) = unique_plan(&p, t);
    draw(&pl);
    let slots = pl.rows.iter().find(|r| r.text.contains("Charm Slots")).unwrap();
    assert_eq!(slots.target, Target::Stat(vec!["implicit.stat_1416292992".into()]));
    assert_eq!(slots.luck(), Some(1.0));
    let on: Vec<&Row> = pl.rows.iter().filter(|r| r.on && matches!(r.target, Target::Stat(_))).collect();
    assert_eq!(on.iter().filter(|r| r.random && r.text.contains("Legacy of")).count(), 4);
    assert_eq!(on.len(), 7); // ещё ячейки оберегов, мгновенное восстановление и усиление за дубликат
    println!("{}", pl.query(&it, &Shop::default(), 0));
}

/// Тот же поиск в течение 15 минут берётся из памяти, другой фильтр, лига или возраст — нет.
#[test]
fn recent_answers() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();
    let (mut r, t) = (Recent::default(), Instant::now());
    let key = Recent::key("L", &pl, &it, &shop);
    r.put(key.clone(), t, Client::default().first(&Fake::new(0), "L", &pl, &it, &shop).unwrap());
    assert_eq!(r.get(&key, t + Duration::from_secs(14 * 60)).unwrap().list.len(), 10);
    assert!(r.get(&key, t + Duration::from_secs(901)).is_none());
    assert_ne!(Recent::key("M", &pl, &it, &shop), key);
    assert_ne!(Recent::key("L", &pl, &it, &Shop { currency: "divine", ..Default::default() }), key);
    pl.range(Preset::Exact);
    assert_ne!(Recent::key("L", &pl, &it, &shop), key);
    for i in 0..110 {
        r.put(i.to_string(), t, Default::default());
    }
    assert!(r.get(&key, t).is_none() && r.get("109", t).is_some());
}

// ---------------------------------------------------------------- список цен с экрана
use crate::scan::{self, Names, Word};

/// Слова строки с координатами: по 10 точек на букву, высота 20.
fn line(text: &str, x: f32, y: f32) -> Vec<Word> {
    let mut at = x;
    text.split_whitespace()
        .map(|s| {
            let w = s.chars().count() as f32 * 10.0;
            let r = Word { text: s.into(), x: at, y, w, h: 20.0 };
            at += w + 8.0;
            r
        })
        .collect()
}

fn rates() -> Market {
    Market::from_site(
        r#"{"league":"L","latest_epoch":5,"items":[
        {"name":"Divine Orb","price_ex":300,"total_vol_ex":9000000},{"name":"Chaos Orb","price_ex":12,"total_vol_ex":900000},
        {"name":"Iron Rune","price_ex":20,"total_vol_ex":90000},{"name":"Greater Iron Rune","price_ex":4,"total_vol_ex":90000},
        {"name":"Perfect Flux","price_ex":7575,"total_vol_ex":900000},{"name":"Verisium","price_ex":0.03,"total_vol_ex":90000},
        {"name":"Uncut Skill Gem (Level 19)","price_ex":5,"total_vol_ex":9000},{"name":"Uncut Skill Gem (Level 20)","price_ex":90,"total_vol_ex":90000},
        {"name":"Warding Rune of Courage","price_ex":300,"total_vol_ex":300}]}"#
            .as_bytes(),
    )
    .unwrap()
}

#[test]
fn screen_list_keeps_the_order() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let lines = vec![
        line("Зх Сфера хаоса", 100.0, 100.0),
        line("2x Божественная сфера", 100.0, 140.0),
        line("©® Совершенный расплав", 100.0, 180.0),
        line("1,250x Веризий", 100.0, 220.0),
        line("Уровень умения 20: Огненный шар", 100.0, 260.0),
        line("Warding Rune of Courage", 100.0, 300.0),
        line("Mageblood", 100.0, 340.0),
    ];
    let v = scan::price(&m, &scan::items(&names, &lines, 480.0..520.0), |_| None);
    let got: Vec<(&str, u32)> = v.iter().map(|x| (x.found.en.as_str(), x.found.count)).collect();
    assert_eq!(got, [("Chaos Orb", 3), ("Divine Orb", 2), ("Perfect Flux", 1), ("Verisium", 1250), ("Fireball (Level 20)", 1), ("Warding Rune of Courage", 1), ("Mageblood", 1)]);
    assert_eq!((scan::best(&v), scan::best(&v[6..])), (Some(2), None));
    assert!(v[5].thin && !v[0].thin && v[4].each.is_none() && v[6].each.is_none());
    // и после записи в файл цена остаётся ценой, а пометка пометкой
    let c = Market::from_bytes(&m.to_bytes()).unwrap();
    assert!(c.thin("Warding Rune of Courage") && c.get("Warding Rune of Courage") == Some(300.0));
}

/// Дешёвая «Большая руна железа» с испорченным первым словом не должна стать дорогой «Руной железа».
#[test]
fn screen_never_guesses_a_shorter_name() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let one = |s: &str| scan::items(&names, &[line(s, 0.0, 0.0)], 480.0..520.0).first().map(|f| (f.en.clone(), f.count, f.unsure));
    assert_eq!(one("Greatcr Iron Rune").unwrap().0, "Greater Iron Rune");
    assert_eq!(one("Gxxxxxr Iron Rune"), None);
    // уровень прочитан неверно: лучше ничего, чем цена другого уровня
    assert_eq!(one("Uncut Skill Gem (Level 2O)"), None);
    assert_eq!(one("Uncut Skill Gem (Level 19)").unwrap().0, "Uncut Skill Gem (Level 19)");
    // так количество пишет сама книга
    assert_eq!(one("Сфера удачи (1)"), Some(("Orb of Chance".into(), 1, false)));
    assert_eq!(one("Сфера хаоса(12)"), Some(("Chaos Orb".into(), 12, false)));
    assert_eq!(one("Веризий (1 250)"), Some(("Verisium".into(), 1250, false)));
    assert_eq!(one("Uncut Skill Gem (Level 20) (2)"), Some(("Uncut Skill Gem (Level 20)".into(), 2, false)));
    // число без «x» не умножаем, а помечаем
    assert_eq!(one("7 Chaos Orb"), Some(("Chaos Orb".into(), 1, true)));
    assert_eq!(one("Chaos Orb x7"), Some(("Chaos Orb".into(), 7, false)));
    assert_eq!(one("3 x Chaos Orb"), Some(("Chaos Orb".into(), 3, false)));
}

#[test]
fn screen_columns_and_wrapping() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    // две подписи в одной строке, далеко друг от друга
    let mut two = line("Chaos Orb", 0.0, 0.0);
    two.extend(line("Divine Orb", 400.0, 0.0));
    // название перенесено на вторую строку
    let l = vec![two, line("Warding Rune of", 0.0, 100.0), line("Courage", 30.0, 124.0), line("Chaos Orb", 0.0, 300.0)];
    let v = scan::items(&names, &l, 480.0..520.0);
    let got: Vec<&str> = v.iter().map(|x| x.en.as_str()).collect();
    assert_eq!(got, ["Chaos Orb", "Divine Orb", "Warding Rune of Courage", "Chaos Orb"]);
}

/// Каждое название базы находит само себя, а с ошибкой чтения не превращается в чужое.
#[test]
fn screen_names_survive_misreading() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let (mut exact, mut all, mut kept, mut wrong) = (0, 0, 0, vec![]);
    let mut seed = 7u32;
    let mut rnd = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % n
    };
    for (n, e) in p.entries().filter(|e| e.ns == Ns::Item && trade_category(e.category).is_none()).enumerate() {
        for s in [e.en, e.ru] {
            let find = |s: &str| scan::items(&names, &[line(s, 0.0, 0.0)], 480.0..520.0).first().map(|f| f.en.clone());
            exact += (find(s).as_deref() == Some(e.en)) as usize;
            all += 1;
            if n % 4 != 0 {
                continue;
            }
            let mut c: Vec<char> = s.chars().collect();
            let i = rnd(c.len());
            if !c[i].is_alphabetic() {
                continue;
            }
            c[i] = ['ц', 'l', 'и', 'r'][rnd(4)];
            let bad: String = c.into_iter().collect();
            match find(&bad) {
                Some(f) if f == e.en => kept += 1,
                Some(f) => wrong.push(format!("{bad} ({}) -> {f}", e.en)),
                None => {}
            }
        }
    }
    println!("точно {exact} из {all}, с ошибкой узнано {kept}, перепутано {}: {wrong:#?}", wrong.len());
    assert!(exact * 100 >= all * 97);
    assert!(wrong.len() * 200 <= kept);
}

/// Общая награда видна без цены, заголовок книги — нет; после прокрутки строки складываются без повторов.
#[test]
fn book_rows_without_price() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let page = |l: &[Vec<Word>]| scan::items(&names, l, 480.0..520.0);
    let a = page(&[line("Рунотворческие комбинации", 100.0, 0.0), line("Уникальный шлем", 352.0, 50.0), line("Сфера хаоса (1)", 350.0, 100.0)]);
    let b = page(&[line("Сфера хаоса (1)", 350.0, 50.0), line("Divine Orb (1)", 360.0, 100.0)]);
    let v = scan::price(&m, &scan::merge(a, b, true), |_| None);
    let got: Vec<&str> = v.iter().map(|x| x.found.name.as_str()).collect();
    assert_eq!(got, ["Уникальный шлем", "Сфера хаоса", "Divine Orb"]);
    assert!(v[0].each.is_none() && scan::best(&v) == Some(2));
}

/// Прокрутка в обе стороны не ломает порядок книги и не плодит строк.
#[test]
fn book_scrolls_in_order() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let page = |rows: &[&str]| scan::items(&names, &rows.iter().enumerate().map(|(i, s)| line(s, 0.0, i as f32 * 50.0)).collect::<Vec<_>>(), 480.0..520.0);
    let show = |v: Vec<scan::Found>| v.iter().map(|f| format!("{}{}", f.count, &f.en[..1])).collect::<Vec<_>>().join(" ");
    let (chaos, divine, flux, iron) = ("Chaos Orb (3)", "Divine Orb (1)", "Perfect Flux (2)", "Iron Rune (1)");
    assert_eq!(show(scan::merge(page(&[chaos, divine, flux]), page(&[flux, iron]), true)), "3C 1D 2P 1I");
    assert_eq!(show(scan::merge(page(&[flux, iron]), page(&[chaos, divine, flux]), true)), "3C 1D 2P 1I");
    assert_eq!(show(scan::merge(page(&[chaos, flux, chaos]), page(&[chaos, flux, chaos]), true)), "3C 2P 3C");
    assert_eq!(show(scan::merge(page(&[chaos, divine]), page(&[flux, iron]), true)), "2P 1I");
    // то же название с другим количеством — другая строка, а неразобранное количество уточняется
    assert_eq!(show(scan::merge(page(&[chaos, divine]), page(&[divine, "Chaos Orb (2)"]), true)), "3C 1D 2C");
    let mut bad = page(&["Chaos Orb", divine]);
    scan::doubt(&mut bad, &m);
    assert!(bad[0].unsure && !bad[1].unsure);
    assert_eq!(show(scan::merge(bad, page(&[chaos, divine]), true)), "3C 1D");
}

/// Панель закреплена, а книга открыта уже другая: прежние строки к ней не добавляются (24.12.2026, было 13 строк вместо 6).
#[test]
fn another_book_starts_a_new_list() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let page = |rows: &[&str]| scan::items(&names, &rows.iter().enumerate().map(|(i, s)| line(s, 0.0, i as f32 * 50.0)).collect::<Vec<_>>(), 0.0..900.0);
    let (alch, chaos, two, alloy, kings, one) = ("Сфера алхимии (1)", "Сфера хаоса (1)", "Сфера возвышения (2)", "Рунный сплав (1)", "Сфера царей (1)", "Сфера возвышения (1)");
    let before = page(&["Сфера отмены (1)", "Большая руна железа (1)", alch, "Веризий (40)", chaos, "Руна железа (1)", one]);
    let now = page(&[alch, chaos, two, alloy, kings, one]);
    assert_eq!((before.len(), now.len()), (7, 6));
    for bar in [false, true] {
        assert_eq!(scan::merge(before.clone(), now.clone(), bar), now);
        assert_eq!(scan::merge(now.clone(), before.clone(), bar), before);
    }
    // короткая книга, все строки которой случайно были и в прежней
    let small = page(&[alch, chaos]);
    assert_eq!(scan::merge(now.clone(), small.clone(), false), small);
    // а это прокрутка: общие строки подряд, новые с одной стороны; одну строку закрыл чат
    let next = page(&[two, alloy, one, "Веризий (40)", "Руна железа (1)"]);
    assert_eq!(scan::merge(now.clone(), next, true).len(), 8);
    // вернулись к началу книги — список остаётся полным
    assert_eq!(scan::merge(now.clone(), page(&[alch, chaos, two]), true).len(), 6);
}

/// Полоса прокрутки на настоящих снимках: у длинной книги она есть, у короткой нет.
#[test]
fn book_scroll_bar() {
    let see = |d: &[u8]| {
        let i = crate::png::decode(d).unwrap();
        let (w, h) = (1920, 1080);
        let mut px = vec![0u8; w * h * 4];
        for (y, row) in i.px.chunks_exact(i.w as usize * 4).enumerate() {
            px[(y * w + 540) * 4..][..row.len()].copy_from_slice(row);
        }
        scan::bar(&px, w, h)
    };
    assert!(see(include_bytes!("shots/book_bar.png")));
    assert!(!see(include_bytes!("shots/book_no_bar.png")));
}

/// Умения и камни поддержки, испорченное первое слово, груда веризия.
#[test]
fn book_reads_skills() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let one = |s: &str| {
        let w = line(s, 0.0, 0.0);
        let right = w.last().map_or(0.0, |w| w.x + w.w);
        scan::items(&names, &[w], right - 1.0..right + 1.0).first().map(|f| (f.en.clone(), f.name.clone())).unwrap_or_default()
    };
    let is = |s: &str, en: &str, name: &str| assert_eq!(one(s), (en.into(), name.into()), "{s}");
    is("4) Уровень умения 20: Взрывная агония", "Detonate Living (Level 20)", "Уровень умения 20: Взрывная агония");
    is("4)Уровень умения 20: Взрывная агония", "Detonate Living (Level 20)", "Уровень умения 20: Взрывная агония");
    is("Уровень умения 20: Кольцо морозного пламени", "Frostflame Nova (Level 20)", "Уровень умения 20: Кольцо морозного пламени");
    is("® Уровенъ умения 2О: Отталкиванис", "Repulsion (Level 20)", "Уровень умения 20: Отталкивание");
    is("Уровень умения 20 : Вечный марш", "Eternal March (Level 20)", "Уровень умения 20: Вечный марш");
    is("Skill Level 19: Conductive Runes", "Conductive Runes (Level 19)", "Skill Level 19: Conductive Runes");
    is("4) Уровень умения 20: Ыыыыы ъъъъ", "", "Уровень умения 20: Ыыыыы ъъъъ");
    is("Поддержка: Сотрясающие руны", "Concussive Runes (Support)", "Поддержка: Сотрясающие руны");
    is("Поддер*****Сотрясающие руны", "Concussive Runes (Support)", "Поддержка: Сотрясающие руны");
    is("бро просто он *****бол Сотрясающие руны", "Concussive Runes (Support)", "Поддержка: Сотрясающие руны");
    is("Миал руна барьера (1)", "Lesser Ward Rune", "Малая руна барьера");
    is("Груда веризия", "Verisium Pile", "Груда веризия");
    assert_eq!(one("Uncut Skill Gem (Level 20)").0, "Uncut Skill Gem (Level 20)");
    // каждое умение находит само себя, на обоих языках
    for e in p.entries().filter(|e| e.ns == Ns::Gem && !e.category.starts_with("Uncut") && !e.category.starts_with("Support")) {
        for (head, s) in [("Skill Level", e.en), ("Уровень умения", e.ru)] {
            assert_eq!(one(&format!("{head} 20: {s}")).0, format!("{} (Level 20)", e.en));
        }
    }
}

/// Цена умения берётся из базы цен по лотам, а чего там нет, ищет кнопка.
#[test]
fn book_prices_skills() {
    use crate::uniq::{gem, unpriced_book, Quote};
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let rows = ["Уровень умения 20: Отталкивание", "Уровень умения 20: Вечный марш", "Уровень умения 20: Скайфолл", "Поддержка: Сотрясающие руны", "Груда веризия", "Сфера хаоса (3)", "Uncut Skill Gem (Level 20) (1)"];
    let found = scan::items(&names, &rows.iter().enumerate().map(|(i, s)| line(s, 0.0, i as f32 * 50.0)).collect::<Vec<_>>(), 0.0..900.0);
    let v = scan::price(&m, &found, |n| match n {
        "Repulsion (Level 20)" => Some(Quote { low: 50.0, high: 50.0, ..Default::default() }),
        "Eternal March (Level 20)" => Some(Quote::default()),
        _ => None,
    });
    let got: Vec<_> = v.iter().map(|x| (x.total(), x.lots, x.unsold)).collect();
    assert_eq!(got, [(Some(50.0), true, false), (None, false, true), (None, false, false), (None, false, false), (None, false, true), (Some(36.0), false, false), (Some(90.0), false, false)]);
    assert_eq!(scan::best(&v), Some(6));
    assert_eq!(unpriced_book(&p, &v), ["Concussive Runes (Support)"]);
    assert_eq!((gem("Repulsion (Level 20)"), gem("Concussive Runes (Support)")), (Some(("Repulsion", Some(20))), Some(("Concussive Runes", None))));
    assert_eq!((gem("Uncut Skill Gem (Level 20)"), gem("Mageblood")), (None, None));
}

/// Настоящий снимок книги, прочитанный программой tesseract вместо Windows: BOOK_SHOT=файл BGRA, BOOK_W=ширина.
/// cargo test book_shot -- --ignored --nocapture
#[test]
#[ignore]
fn book_shot() {
    let px = std::fs::read(std::env::var("BOOK_SHOT").unwrap()).unwrap();
    let w: usize = std::env::var("BOOK_W").unwrap().parse().unwrap();
    let h = px.len() / 4 / w;
    let k = |v: f32| (h as f32 * v) as usize;
    let (x0, x1, y0, y1) = (k(0.045), k(0.502), k(0.08), k(0.68));
    let part: Vec<u8> = (y0..y1).flat_map(|y| &px[(y * w + x0) * 4..(y * w + x1) * 4]).copied().collect();
    let g = scan::prepare(&part, x1 - x0, y1 - y0, 10000);
    let read = |g: &scan::Gray| {
        use std::io::Write;
        let mut c = std::process::Command::new("tesseract").args(["-", "-", "-l", "rus", "--psm", "11", "tsv"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let mut d = format!("P5 {} {} 255\n", g.w, g.h).into_bytes();
        d.extend(&g.px);
        c.stdin.take().unwrap().write_all(&d).unwrap();
        let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
        let mut lines: std::collections::BTreeMap<Vec<u32>, Vec<Word>> = Default::default();
        for c in out.lines().skip(1).map(|l| l.split('\t').collect::<Vec<_>>()).filter(|c| c.len() == 12 && c[0] == "5" && !c[11].trim().is_empty()) {
            let n = |i: usize| c[i].parse::<f32>().unwrap();
            lines.entry((2..5).map(|i| n(i) as u32).collect()).or_default().push(Word { text: c[11].into(), x: n(6), y: n(7), w: n(8), h: n(9) });
        }
        lines.into_values().collect::<Vec<_>>()
    };
    let (p, m) = (Pack::load(), rates());
    println!("полоса прокрутки: {}", scan::bar(&px, w, h));
    for f in scan::page(&Names::new(&p, &m), &m, &g, 0.96..1.01, &read(&g), read, |s| println!("{s}")) {
        println!("{:4.0} {}x {} [{}]", f.y, f.count, f.name, f.en);
    }
}

/// «(3)» отдельно от названия: в другой строке, далеко справа или с буквой вместо цифры.
#[test]
fn book_count_is_not_lost() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let got = |l: &[Vec<Word>]| scan::items(&names, l, 480.0..520.0).iter().map(|f| (f.count, f.counted)).collect::<Vec<_>>();
    let mut far = line("Chaos Orb", 0.0, 0.0);
    far.extend(line("(3)", 140.0, 2.0));
    assert_eq!(got(&[far]), [(3, true)]);
    assert_eq!(got(&[line("Chaos Orb", 0.0, 0.0), line("Divine Orb (2)", 0.0, 50.0), line("(3)", 110.0, 3.0)]), [(3, true), (2, true)]);
    for s in ["Сфера хаоса (Э)", "Сфера хаоса (З)", "Сфера хаоса (з)", "Сфера хаоса З)", "Большая руна железа (З)"] {
        assert_eq!(got(&[line(s, 0.0, 0.0)]), [(3, true)], "{s}");
    }
    assert_eq!(got(&[line("Сфера хаоса (ж)", 0.0, 0.0)]), [(1, false)]);
}

/// trade2, который считает запросы, может отвечать 429 и находить лоты не с первого раза.
struct Strict { log: std::cell::RefCell<Vec<String>>, wait: std::cell::Cell<Option<u64>>, only: &'static str, empty: std::cell::Cell<usize> }
impl Strict {
    fn new() -> Self { Strict { log: Default::default(), wait: Default::default(), only: "", empty: Default::default() } }
    fn sent(&self) -> usize { self.log.borrow().len() }
}
impl Http for Strict {
    fn send(&self, m: &str, _: &str, path: &str, _: Option<&str>) -> Result<Resp, String> {
        self.log.borrow_mut().push(format!("{m} {path}"));
        if let Some(s) = self.wait.get().filter(|_| m.starts_with(self.only)) {
            return Ok(Resp { status: 429, headers: vec![("Retry-After".into(), s.to_string())], body: vec![] });
        }
        let ids: Vec<String> = if self.empty.get() > 0 { vec![] } else { (0..50).map(|i| i.to_string()).collect() };
        let b = if m == "POST" {
            self.empty.set(self.empty.get().saturating_sub(1));
            serde_json::json!({"id": "Q", "total": ids.len(), "result": ids}).to_string()
        } else {
            serde_json::from_str::<serde_json::Value>(SWORDS).unwrap()["exact"].to_string()
        };
        Ok(Resp { status: 200, headers: vec![], body: b.into_bytes() })
    }
}

/// После лимита запросов нет ни во время отсчёта, ни после него, пока игрок не нажмёт кнопку.
#[test]
fn limit_waits_for_the_click() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();
    let (h, mut d) = (Strict::new(), Desk::default());
    let first = d.search(&h, "L", &pl, &it, &shop, How::Auto).unwrap();
    assert_eq!((first.list.len(), h.sent()), (20, 3));
    let saved = pl.clone();

    // другие условия, сервер отвечает 429 и велит ждать 2 с
    pl.rows.iter_mut().filter(|r| r.target == Target::Num("equipment_filters", "dps")).for_each(|r| r.on = true);
    pl.range(Preset::Exact);
    h.wait.set(Some(2));
    let t = Instant::now();
    let Err(Trouble::Limit(until)) = d.search(&h, "L", &pl, &it, &shop, How::Auto) else { panic!() };
    let wait = until.duration_since(t).as_secs_f32();
    assert!((1.9..2.5).contains(&wait), "время берём из ответа сервера: {wait}");
    h.wait.set(None);
    let n = h.sent();
    assert!(d.held());
    // во время отсчёта не помогает и кнопка, сохранённая цена видна
    for again in [How::Auto, How::Click, How::Fresh] {
        assert_eq!(d.search(&h, "L", &pl, &it, &shop, again).err(), Some(Trouble::Limit(until)));
    }
    assert_eq!(d.search(&h, "L", &saved, &it, &shop, How::Auto).unwrap().at, first.at);
    assert!(d.more(&h, first).is_err());
    // время вышло, но кнопку не нажимали
    std::thread::sleep(until.saturating_duration_since(Instant::now()) + Duration::from_millis(20));
    assert!(matches!(d.search(&h, "L", &pl, &it, &shop, How::Auto), Err(Trouble::Limit(_))));
    assert_eq!(h.sent(), n);
    // клик снимает паузу, следующий поиск идёт сам
    assert!(d.search(&h, "L", &pl, &it, &shop, How::Fresh).is_ok() && !d.held());
    pl.range(Preset::Wide);
    assert!(d.search(&h, "L", &pl, &it, &shop, How::Auto).is_ok());
}

/// Тот же предмет не тратит запрос, другая лига не получает чужую цену.
#[test]
fn same_item_is_free() {
    let p = Pack::load();
    let shop = Shop::default();
    let (h, mut d) = (Strict::new(), Desk::default());
    let mut go = |league: &str, again: How| {
        // предмет каждый раз разбирается заново, как при новом Alt+E
        let it = parse(&p, SWORD).unwrap();
        d.search(&h, league, &plan(&p, &it, 0.1, None), &it, &shop, again).unwrap();
        h.sent()
    };
    assert_eq!([go("A", How::Auto), go("A", How::Auto), go("B", How::Auto), go("A", How::Auto), go("B", How::Auto)], [3, 3, 6, 6, 6]);
    assert!(h.log.borrow()[3].ends_with("/B"));
    assert_eq!(go("A", How::Fresh), 9);
}

/// Поиск, оборванный лимитом, продолжается с того же места: сделанные запросы не повторяются.
#[test]
fn cut_search_goes_on() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let (pl, shop) = (plan(&p, &it, 0.1, None), Shop::default());
    // лоты не отдали
    let (h, mut c) = (Strict { only: "GET", ..Strict::new() }, Client::default());
    h.wait.set(Some(0));
    assert!(c.first(&h, "L", &pl, &it, &shop).is_err() && c.limited.is_some());
    h.wait.set(None);
    assert_eq!(c.first(&h, "L", &pl, &it, &shop).unwrap().list.len(), 10);
    assert_eq!(h.log.borrow().iter().map(|l| &l[..4]).collect::<Vec<_>>(), ["POST", "GET ", "GET "]);
    // точных лотов нет, а на мягкий поиск лимита не хватило: свой счётчик, без обращения к серверу
    let (h, mut c) = (Strict::new(), Client::default());
    c.first(&h, "L", &pl, &it, &shop).unwrap();
    for _ in 0..3 {
        c.find(&h, "L", "{}").unwrap();
    }
    h.empty.set(1);
    let n = h.sent();
    assert!(c.first(&h, "L", &pl, &it, &shop).is_err());
    assert!(c.limited.is_some_and(|t| t > Instant::now() + Duration::from_secs(8)));
    assert_eq!(h.sent(), n + 1);
}

/// Строки выбрал игрок: чужих вещей вместо его меча не будет, и на поиск уходит один запрос.
#[test]
fn chosen_lines_are_never_loosened() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    for r in pl.rows.iter_mut().filter(|r| matches!(r.target, Target::Num(_, "dps"))) {
        r.on = true;
        r.min = Some(625.0);
    }
    let shop = Shop::default();
    let dps = |pl: &Plan, l| pl.query(&it, &shop, l)["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"].as_f64();
    // даже в мягком поиске УВС остаётся
    assert_eq!([dps(&pl, 0), dps(&pl, 1), dps(&pl, 2)], [Some(625.0), Some(531.0), Some(437.0)]);
    let soft = Recent::key("L", &pl, &it, &shop);
    pl.chosen = true;
    assert_ne!(Recent::key("L", &pl, &it, &shop), soft);
    let h = Fake::new(9);
    let f = Client::default().first(&h, "L", &pl, &it, &shop).unwrap();
    assert_eq!((f.total, f.relaxed, h.log.borrow().len()), (0, 0, 1));
    pl.similar = true;
    Client::default().first(&h, "L", &pl, &it, &shop).unwrap();
    assert_eq!(h.log.borrow().len(), 4);
    pl.chosen = false;
    pl.range(Preset::Exact);
    assert!(pl.strict());
    pl.range(Preset::Quick);
    assert!(!pl.strict());
}

/// Белая, синяя и редкая вещь ищутся только среди своей редкости, как бы мягко ни искали. Снятая отметка убирает условие.
#[test]
fn rarity_is_strict() {
    let p = Pack::load();
    let shop = Shop::default();
    let mut keys = vec![];
    for (name, want) in [("Normal", "normal"), ("Magic", "magic"), ("Rare", "rare")] {
        let it = parse(&p, &format!("Item Class: Rings\nRarity: {name}\n{}Sapphire Ring\n--------\nItem Level: 81\n", if name == "Rare" { "Doom Loop\n" } else { "" })).unwrap();
        let mut pl = plan(&p, &it, 0.1, None);
        let asked = |pl: &Plan| (0..3).map(|l| pl.query(&it, &shop, l)["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        for preset in [Preset::Exact, Preset::Quick, Preset::Wide] {
            pl.range(preset);
            assert_eq!(asked(&pl), [want; 3], "{name}");
        }
        pl.similar = true; // «Показать похожие»
        assert_eq!(asked(&pl), [want; 3], "{name}");
        // цена, найденная для другой редкости, из памяти не берётся
        let key = Recent::key("L", &pl, &it, &shop);
        assert!(!keys.contains(&key));
        keys.push(key);
        pl.rows.iter_mut().filter(|r| r.target == Target::Rarity).for_each(|r| r.on = false);
        assert_eq!(asked(&pl), ["nonunique"; 3], "{name}");
    }
}

/// Когда таких статов много, они лежат в одной группе: отдельные группы trade2 считает слишком сложным запросом.
#[test]
fn stats_with_two_ids_share_one_group() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    let mut n = 0;
    for r in pl.rows.iter_mut() {
        r.on = false;
        if let (true, Target::Stat(ids)) = (r.is_mod(), &mut r.target) {
            let twin = ids[0].replace("explicit", "fractured");
            *ids = vec![ids[0].clone(), twin];
            r.on = true;
            n += 1;
        }
    }
    assert!(n >= 5);
    let shape = |l| {
        let q = pl.query(&it, &Shop::default(), l);
        q["query"]["stats"].as_array().unwrap().iter().map(|g| (g["filters"].as_array().unwrap().len(), g["value"]["min"].as_u64())).collect::<Vec<_>>()
    };
    assert_eq!(shape(0), [(0, None), (n * 2, Some(n as u64))]);
    assert_eq!(shape(1), [(n * 2, Some(n as u64 - 1))]);
    assert_eq!(shape(2), [(0, None), (4, Some(2))]);
}

/// Автопоиск не стопорится после четырёх вещей, а доходит до критичного остатка лимита;
/// карты и серии однотипных предметов пропускаются вплоть до последнего резервного слота.
#[test]
fn many_searches_wait_for_the_button() {
    let p = Pack::load();
    let sword = parse(&p, SWORD).unwrap();
    let (pl, shop) = (plan(&p, &sword, 0.1, None), Shop::default());
    let (h, mut d) = (Strict::new(), Desk::default());
    let mut go = |league: &str, again: How| d.search(&h, league, &pl, &sword, &shop, again).map(|_| h.sent());
    // первые пять однотипных поисков (в рамках короткого окна 5/10) проходят автоматически без кнопки
    for (i, l) in ["A", "B", "C", "D", "E"].into_iter().enumerate() {
        assert_eq!(go(l, How::Auto), Ok(3 * (i + 1)));
    }
    assert_eq!(go("A", How::Auto), Ok(15)); // память отвечает мгновенно
    // кнопка с новыми условиями: недавний ответ берём из памяти
    assert_eq!(go("A", How::Click), Ok(15));
    // заполненный 10-секундный слот даёт короткую паузу pace(), которую поток пережидает сам
    assert!(d.pace(Instant::now()).is_some_and(|w| w <= Desk::PACE_MAX));
    // игрок переключил строку и вернул обратно: точный ответ уже есть
    let mut own = pl.clone();
    own.chosen = true;
    let n = h.sent();
    assert!(d.search(&h, "A", &own, &sword, &shop, How::Click).unwrap().at.is_some() && h.sent() == n);

    // лимит: клик после истечения снимает паузу и снова включает автопоиск
    let (h, mut d) = (Strict::new(), Desk::default());
    let mut go = |league: &str, again: How| d.search(&h, league, &pl, &sword, &shop, again).map(|_| ());
    assert!(go("A", How::Auto).is_ok() && go("B", How::Auto).is_ok());
    h.wait.set(Some(0));
    assert!(matches!(go("C", How::Auto), Err(Trouble::Limit(_))));
    h.wait.set(None);
    assert!(matches!(go("C", How::Auto), Err(Trouble::Limit(_))));
    assert_eq!([go("C", How::Fresh), go("D", How::Auto)], [Ok(()), Ok(())]);

    // серия карт (однозапросные) и серия однотипных вещей проходят при 13/15, а разные редкие уже ждут кнопку;
    // на 14/15 (остался последний слот) кнопка нужна всем, а клик всё ещё проходит.
    let map = parse(&p, "Item Class: Waystones\nRarity: Rare\nTest\nWaystone (Tier 15)\n--------\nItem Rarity: +29% (augmented)\n--------\nItem Level: 80\n").unwrap();
    let map_pl = plan(&p, &map, 0.1, None);
    let ring = parse(&p, "Item Class: Rings\nRarity: Rare\nDoom Loop\nSapphire Ring\n--------\nItem Level: 81\n--------\n+90 to maximum Life\n").unwrap();
    let ring_pl = plan(&p, &ring, 0.1, None);
    let t = Instant::now() + Duration::from_secs(1000);
    let state = |n: u32| Resp {
        status: 200,
        body: vec![],
        headers: vec![
            ("x-rate-limit-rules".into(), "Ip".into()),
            ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,600:21600:3600".into()),
            ("x-rate-limit-ip-state".into(), format!("1:10:0,{n}:60:0,{n}:300:0,{n}:21600:0")),
        ],
    };
    let mut lim = Limiter::new(&[(5, 10), (15, 60), (30, 300)]);
    lim.hit(t);
    lim.learn(&state(13), t);
    assert!(lim.tight(t) && !lim.critical(t));
    // при 13/15 для нового разнотипного редкого предмета уже Ask, а для карты (levels==1) и серии однотипных — ещё авто
    let mut d_crit = Desk::default();
    struct StateHttp(u32, Strict);
    impl Http for StateHttp {
        fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
            let mut r = self.1.send(m, h, path, body)?;
            if m == "POST" {
                let n = self.0;
                r.headers = vec![
                    ("x-rate-limit-rules".into(), "Ip".into()),
                    ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,600:21600:3600".into()),
                    ("x-rate-limit-ip-state".into(), format!("1:10:0,{n}:60:0,{n}:300:0,{n}:21600:0")),
                ];
            }
            Ok(r)
        }
    }
    let sh13 = StateHttp(13, Strict::new());
    // первый запрос — меч, получает состояние 13/15
    assert!(d_crit.search(&sh13, "L1", &pl, &sword, &shop, How::Auto).is_ok());
    // следом кольцо (другая категория, не серия) при 13/15 -> ждёт кнопку
    assert_eq!(d_crit.search(&sh13, "L2", &ring_pl, &ring, &shop, How::Auto).err(), Some(Trouble::Ask));
    // а вот второй меч подряд (серия однотипных) при 13/15 -> проходит автоматически!
    assert!(d_crit.search(&sh13, "L2", &pl, &sword, &shop, How::Auto).is_ok());
    // теперь 14/15 — остался последний слот, поэтому даже третий меч ждёт кнопку
    assert_eq!(d_crit.search(&sh13, "L3", &pl, &sword, &shop, How::Auto).err(), Some(Trouble::Ask));
    // и карта (однозапросная, levels == 1) при 13/15 проходит автоматически даже после другой категории!
    let mut d_map = Desk::default();
    assert!(d_map.search(&sh13, "L1", &pl, &sword, &shop, How::Auto).is_ok());
    assert!(d_map.search(&sh13, "L2", &map_pl, &map, &shop, How::Auto).is_ok());
    // на 14/15 остался последний слот — даже карта ждёт кнопку, но клик работает сразу
    assert_eq!(d_map.search(&sh13, "L3", &map_pl, &map, &shop, How::Auto).err(), Some(Trouble::Ask));
    assert!(d_map.search(&sh13, "L3", &map_pl, &map, &shop, How::Click).is_ok());
}

#[test]
fn nearly_spent_limit_needs_the_button() {
    let (mut l, t) = (Limiter::new(&[(5, 10), (15, 60), (30, 300), (600, 21600)]), Instant::now());
    for i in 0..12 {
        l.hit(t + Duration::from_secs(i * 2));
    }
    let now = t + Duration::from_secs(24);
    // 12 из 15: ещё не критично ни для обычных, ни для серий
    assert!(!l.tight(now) && !l.critical(now));
    // 13 из 15 (осталось 2 слота): критично для обычных редких, но серии карт ещё пропускаются
    l.hit(now);
    assert!(l.tight(now) && !l.critical(now));
    // 14 из 15 (остался 1 слот): критично для всех, потом само отпускает
    l.hit(now);
    assert!(l.tight(now) && l.critical(now));
    assert!(!l.tight(t + Duration::from_secs(90)) && !l.critical(t + Duration::from_secs(90)));
}

/// Режим меняет только числа. Какие строки выбраны, не меняет ни он, ни доизученный рынок.
#[test]
fn modes_change_numbers_only() {
    let p = Pack::load();
    for (n, t) in samples(EN).into_iter().chain(samples(RU)).chain([("меч", SWORD)]) {
        let it = parse(&p, t).unwrap();
        let mut pl = plan(&p, &it, 0.1, None);
        let on = pl.marks();
        for (m, k) in [(Preset::Exact, 1.0), (Preset::Wide, 0.9), (Preset::Quick, 0.95)] {
            pl.range(m);
            assert_eq!(pl.marks(), on, "{n}");
            for r in pl.rows.iter().filter(|r| r.sect == Sect::Props && matches!(r.target, Target::Num(_, "dps" | "pdps" | "ar" | "ev" | "es"))) {
                let (v, min) = (r.value.unwrap(), r.min.unwrap());
                assert!(min <= v * k + 0.01 && min > v * k - 1.01, "{n} {m:?}: {} {v} -> {min}", r.text);
            }
        }
    }
}

#[test]
fn same_item_keeps_its_lines() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let (mut mem, t) = (Picks::default(), Instant::now());
    let mut a = plan(&p, &it, 0.1, None);
    mem.settle("меч".into(), &mut a, t);
    // рынок доизучился, и программа выбрала бы иначе
    let mut b = plan(&p, &it, 0.1, None);
    b.rows.iter_mut().for_each(|r| r.on = false);
    let mut c = b.clone();
    mem.settle("меч".into(), &mut b, t + Duration::from_secs(600));
    assert_eq!(b.marks(), a.marks());
    mem.settle("меч".into(), &mut c, t + Duration::from_secs(1000));
    assert_ne!(c.marks(), a.marks());
    // на экране при этом остаются и числа, введённые игроком
    a.rows[3].min = Some(7.0);
    a.chosen = true;
    c.keep(&a);
    assert!(c.marks() == a.marks() && c.rows[3].min == Some(7.0) && c.strict());
}

/// Основа программы: в запросе ровно то, что отмечено в окне, с теми же числами. Все предметы, случайный выбор строк.
#[test]
fn query_is_what_the_window_shows() {
    let p = Pack::load();
    let mut seed = 11u32;
    let mut rnd = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % n
    };
    let mut checked = 0;
    for (n, t) in samples(EN).into_iter().chain(samples(RU)).chain([("меч", SWORD)]) {
        let it = parse(&p, t).unwrap();
        for _ in 0..40 {
            let mut pl = plan(&p, &it, 0.1, None);
            pl.range([Preset::Quick, Preset::Exact, Preset::Wide][rnd(3) as usize]);
            pl.chosen = true;
            for r in pl.rows.iter_mut().filter(|r| r.target != Target::Unknown) {
                r.on = rnd(2) == 0;
                if r.value.is_some() && rnd(4) == 0 {
                    (r.min, r.max) = (Some(rnd(50) as f32), (rnd(2) == 0).then(|| 50.0 + rnd(50) as f32));
                }
            }
            let shop = Shop { status: ["securable", "online"][rnd(2) as usize], currency: ["", "divine", "chaos"][rnd(3) as usize], listed: ["", "1day"][rnd(2) as usize] };
            let q = pl.query(&it, &shop, 0);
            assert_eq!((q.to_string(), pl.levels()), (pl.clone().query(&it, &shop, 0).to_string(), 1));
            let q = &q["query"];
            let f = |g: &str, k: &str| q["filters"][g]["filters"][k].clone();
            let near = |v: &serde_json::Value, x: Option<f32>| match x { None => v.is_null(), Some(x) => (v.as_f64().unwrap() as f32 - x).abs() < 0.006 };
            let want_status = if crate::eval::on_exchange(&it) && shop.status == "securable" { "available" } else { shop.status };
            assert_eq!(q["status"]["option"], want_status);
            assert_eq!(f("trade_filters", "price")["option"].as_str().unwrap_or(""), shop.currency);
            assert_eq!(f("trade_filters", "indexed")["option"].as_str().unwrap_or(""), shop.listed);
            let stats: Vec<&serde_json::Value> = q["stats"].as_array().unwrap().iter().flat_map(|g| g["filters"].as_array().unwrap()).collect();
            let (mut want, mut nums, mut pairs) = (0, 0, 0);
            if it.unrevealed > 0 {
                want += 1;
                assert!(stats.iter().any(|s| s["id"] == "pseudo.pseudo_number_of_unrevealed_mods" && s["value"]["min"] == it.unrevealed));
            }
            for r in &pl.rows {
                match &r.target {
                    Target::Num(g, k) => {
                        let v = f(g, k);
                        if r.on && (r.min.is_some() || r.max.is_some()) {
                            nums += 1;
                            assert!(near(&v["min"], r.min) && near(&v["max"], r.max), "{n}: {} {v}", r.text);
                        } else {
                            assert!(v.is_null(), "{n}: лишнее условие {k} {v}");
                        }
                    }
                    Target::Stat(ids) if r.on => {
                        want += ids.len();
                        pairs += (ids.len() > 1) as u64;
                        for id in ids {
                            assert!(stats.iter().any(|s| s["id"] == *id && near(&s["value"]["min"], r.min) && near(&s["value"]["max"], r.max)), "{n}: нет {id}");
                        }
                    }
                    Target::Corrupted => assert_eq!(f("misc_filters", "corrupted").is_null(), !r.on, "{n}"),
                    Target::Unidentified => assert_eq!(f("misc_filters", "identified").is_null(), !r.on, "{n}"),
                    _ => {}
                }
            }
            assert_eq!(stats.len(), want, "{n}: лишние свойства");
            let need: u64 = q["stats"].as_array().unwrap().iter().skip(1).map(|g| g["value"]["min"].as_u64().unwrap()).sum();
            assert_eq!(need, pairs, "{n}");
            checked += nums + want;
        }
    }
    println!("сверено условий: {checked}");
    assert!(checked > 3000);
}

/// Так отвечает trade2: 14 запросов за 6 часов, но за последнюю минуту всего один. Ждать нечего.
#[test]
fn old_searches_do_not_block() {
    let reply = |state: &str| Resp { status: 200, body: vec![], headers: vec![
        ("x-rate-limit-rules".into(), "Ip".into()),
        ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,600:21600:3600".into()),
        ("x-rate-limit-ip-state".into(), state.into())] };
    let t = Instant::now() + Duration::from_secs(30000);
    let fresh = |state: &str| {
        let mut l = Limiter::new(&[(5, 10), (15, 60), (30, 300)]);
        l.hit(t);
        l.learn(&reply(state), t);
        l
    };
    let l = fresh("1:10:0,1:60:0,1:300:0,200:21600:0");
    assert!(l.wait(t).is_zero() && !l.tight(t));
    // чужие запросы за минуту есть: место в 10 секундах свободно, минутное правило помнит о них
    let l = fresh("1:10:0,14:60:0,14:300:0,200:21600:0");
    assert!(l.wait(t).is_zero() && l.tight(t));
    let l = fresh("1:10:0,15:60:0,15:300:0,200:21600:0");
    assert!((45..=61).contains(&l.wait(t).as_secs()), "{:?}", l.wait(t));
    // лимит на 6 часов действительно выбран
    assert!(fresh("1:10:0,1:60:0,1:300:0,600:21600:0").wait(t).as_secs() > 3600);
    // и в сумме за всё время ни одно правило не нарушено
    let mut l = fresh("3:10:0,9:60:0,20:300:0,300:21600:0");
    let (mut now, mut sent) = (t, vec![]);
    for _ in 0..200 {
        now += l.wait(now);
        l.hit(now);
        sent.push(now);
        now += Duration::from_millis(300);
    }
    for (max, win) in [(5, 10), (15, 60), (30, 300)] {
        assert!(sent.windows(max + 1).all(|w| w[max].duration_since(w[0]).as_secs() >= win));
    }
}

/// При паре лотов цена не выглядит точной, а «Показать ещё» оценку не сдвигает.
#[test]
fn few_lots_are_not_an_estimate() {
    let mk = |v: &[f32]| -> Vec<Listing> { v.iter().map(|x| Listing { ex: Some(*x), amount: *x, ..Default::default() }).collect() };
    let e = estimate(&mk(&[298.0, 457.0]), 2, 0).unwrap();
    assert!(e.few && e.trust == 1 && (e.low, e.high) == (298.0, 457.0));
    let v: Vec<f32> = (0..40).map(|i| 10.0 + i as f32).collect();
    let (a, b) = (estimate(&mk(&v[..20]), 227, 0).unwrap(), estimate(&mk(&v), 227, 0).unwrap());
    assert!(!a.few && a == b);
}

const SHIELD: &str = "Item Class: Shields
Rarity: Rare
Sage Rock
Vaal Tower Shield
--------
Quality: +20% (augmented)
Block chance: 37% (augmented)
Armour: 1169 (augmented)
--------
Requires: Level 75, 100 Str
--------
Sockets: S S 
--------
Item Level: 81
--------
15% increased Block chance (rune)
+12 to Strength (rune)
--------
Grants Skill: Raise Shield
--------
{ Prefix Modifier \"A\" (Tier: 1) }
+253(226-256) to Armour
{ Prefix Modifier \"B\" (Tier: 2) }
96(92-100)% increased Armour
{ Prefix Modifier \"C\" (Tier: 1) }
30(27-30)% increased Block chance
{ Suffix Modifier \"D\" (Tier: 3) }
+25(25-27) to Strength
{ Suffix Modifier \"E\" (Tier: 3) }
6% additional Physical Damage Reduction
{ Suffix Modifier \"F\" (Tier: 2) }
+40(36-40)% to Cold Resistance
--------
Corrupted";

/// Щит со скриншота: блок сидит в «Шансе блока», сила с аффикса и руны и сопротивление — в суммах.
#[test]
fn shield_totals() {
    let p = Pack::load();
    let it = parse(&p, SHIELD).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    draw(&pl);
    let find = |pl: &Plan, t: &str| pl.rows.iter().find(|r| r.text.contains(t)).unwrap().clone();
    for t in ["15% increased Block", "30% increased Block", "+12 to Strength", "+25 to Strength", "to Cold Resistance", "increased Armour"] {
        let r = find(&pl, t);
        assert!(r.merged && !r.on, "{t}");
    }
    let (a, r, b) = (find(&pl, "Total attributes"), find(&pl, "Total elemental"), find(&pl, "Block chance:"));
    assert_eq!((a.value, r.value, b.value), (Some(37.0), Some(40.0), Some(37.0)));
    assert!(b.on && b.score >= STRONG && find(&pl, "Armour:").on);
    pl.range(Preset::Exact);
    assert_eq!(find(&pl, "Block chance:").min, Some(37.0));
    pl.rows.iter_mut().for_each(|r| r.on = r.sect == Sect::Total);
    let q = pl.query(&it, &Shop::default(), 0);
    let ids: Vec<&str> = q["query"]["stats"][0]["filters"].as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["pseudo.pseudo_total_elemental_resistance", "pseudo.pseudo_total_attributes"]);
}

/// Ремесленное и расколотое свойство ищется одним кодом explicit: сайт находит его сам.
#[test]
fn affix_has_one_code() {
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let r = pl.rows.iter().find(|r| r.kind == Kind::Crafted).unwrap();
    assert_eq!(r.target, Target::Stat(vec!["explicit.stat_3035140377".into()]));
    assert_eq!(pl.query(&it, &Shop::default(), 0)["query"]["stats"].as_array().unwrap().len(), 1);
}

mod updating {
    use crate::update::*;
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    fn src() -> Source {
        Source::github("https://github.com/someone/WraeScope").unwrap()
    }

    fn body(tag: &str, url: &str, digest: &str) -> Vec<u8> {
        serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": [
            {"name": "notes.txt", "size": 1, "browser_download_url": "x"},
            {"name": ASSET, "size": 5, "digest": digest, "browser_download_url": url}]}).to_string().into_bytes()
    }

    #[test]
    fn release_is_read_strictly() {
        let (url, sum) = ("https://github.com/someone/WraeScope/releases/download/v0.10.0/WraeScope.exe", format!("sha256:{}", "ab".repeat(32)));
        let r = newer(&src(), &body("v0.10.0", url, &sum), ver(0, 9, 9)).unwrap().unwrap();
        assert_eq!((r.version, r.size, r.sha), (ver(0, 10, 0), 5, [0xab; 32]));
        assert_eq!(newer(&src(), &body("v0.10.0", url, &sum), ver(0, 10, 0)), Ok(None));
        assert_eq!(newer(&src(), &body("v0.9.0", url, &sum), ver(0, 10, 0)), Ok(None));
        assert!(newer(&src(), &body("v0.10.0", "https://github.com/other/WraeScope/releases/download/a/WraeScope.exe", &sum), ver(0, 1, 0)).is_err());
        assert!(newer(&src(), &body("v0.10.0", url, "md5:12"), ver(0, 1, 0)).is_err());
        assert!(newer(&src(), &body("v0.10.0", url, &format!("sha256:{}", "я".repeat(32))), ver(0, 1, 0)).is_err());
        assert!(newer(&src(), &body("свежая", url, &sum), ver(0, 1, 0)).is_err());
        assert!(newer(&src(), b"<html>", ver(0, 1, 0)).is_err());
        assert!(newer(&src(), br#"{"tag_name":"v9.0.0","assets":[]}"#, ver(0, 1, 0)) == Err(SOON.into()));
        assert_eq!(newer(&src(), br#"{"tag_name":"v9.0.0","assets":[]}"#, ver(9, 0, 0)), Ok(None));
        for bad in ["", "http://github.com/a/b", "https://github.com/a", "https://github.com/a/b/c", "https://evil.com/a/b"] {
            assert!(Source::github(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn dual_channels_and_asset_selection() {
        let s = src();
        assert_eq!(s.api_for(Channel::Stable), "https://api.github.com/repos/someone/WraeScope/releases/latest");
        assert_eq!(s.api_for(Channel::Beta), "https://api.github.com/repos/someone/WraeScope/releases?per_page=25");

        // порядок версий: 0.5.15 < 0.5.16-beta < 0.5.16-beta.1 < 0.5.16-beta.2 < 0.5.16
        let ord = ["v0.5.15", "v0.5.16-beta", "v0.5.16-beta.1", "v0.5.16-beta2", "v0.5.16"];
        let parsed: Vec<Version> = ord.iter().map(|x| version(x).expect(x)).collect();
        assert!(parsed.windows(2).all(|w| w[0] < w[1]), "{parsed:?}");
        assert_eq!(show(parsed[0]), "0.5.15");
        assert_eq!(show(parsed[1]), "0.5.16-beta");
        assert_eq!(show(parsed[2]), "0.5.16-beta.1");
        assert!(version("v0.5.16-").is_none() && version("v0.5.16-123").is_none());

        let sum = |b: &str| format!("sha256:{}", b.repeat(32));
        let dl = |tag: &str, name: &str| format!("https://github.com/someone/WraeScope/releases/download/{tag}/{name}");
        let asset = |tag: &str, name: &str, hex: &str| {
            serde_json::json!({"name": name, "size": 4096, "digest": sum(hex), "browser_download_url": dl(tag, name)})
        };
        let feed = serde_json::json!([
            {"tag_name": "v0.9.0-beta.1", "draft": true, "prerelease": true, "assets": [asset("v0.9.0-beta.1", "WraeScope_beta.exe", "ff")]},
            {"tag_name": "v0.6.0-beta.2", "draft": false, "prerelease": true, "assets": [
                asset("v0.6.0-beta.2", "WraeScope.exe", "11"),
                asset("v0.6.0-beta.2", "WraeScope_beta.exe", "22")
            ]},
            {"tag_name": "v0.6.0-beta.1", "draft": false, "prerelease": true, "assets": [asset("v0.6.0-beta.1", "WraeScope.exe", "33")]},
            {"tag_name": "v0.5.16", "draft": false, "prerelease": false, "assets": [
                asset("v0.5.16", "WraeScope.exe", "44"),
                asset("v0.5.16", "WraeScope_stable.exe", "55"),
                asset("v0.5.16", "WraeScope_beta.exe", "99")
            ]}
        ])
        .to_string()
        .into_bytes();

        // Stable никогда не берёт prerelease (даже с большим номером) и предпочитает WraeScope_stable.exe
        let st = newer_for(&s, &feed, Channel::Stable, ver(0, 5, 15)).unwrap().unwrap();
        assert_eq!((st.version, st.sha, st.url), (ver(0, 5, 16), [0x55; 32], dl("v0.5.16", "WraeScope_stable.exe")));
        assert_eq!(newer_for(&s, &feed, Channel::Stable, ver(0, 5, 16)), Ok(None));

        // Beta берёт свежайший не-draft выпуск (и prerelease, и stable): здесь 0.6.0-beta.2 > 0.5.16
        let bt = newer_for(&s, &feed, Channel::Beta, beta_ver(0, 6, 0, 1)).unwrap().unwrap();
        assert_eq!((bt.version, bt.sha, bt.url), (beta_ver(0, 6, 0, 2), [0x22; 32], dl("v0.6.0-beta.2", "WraeScope_beta.exe")));
        assert_eq!(newer_for(&s, &feed, Channel::Beta, beta_ver(0, 6, 0, 2)), Ok(None));

        // Когда вышел Stable 0.6.0 и новее беты нет, Beta плавно грузит Stable 0.6.0 (через WraeScope.exe),
        // а после выхода 0.6.1-beta.1 автоматически подхватывает её; Stable остаётся на 0.6.0.
        let stable_newer = serde_json::json!([
            {"tag_name": "v0.6.0", "draft": false, "prerelease": false, "assets": [
                asset("v0.6.0", "WraeScope.exe", "60"),
                asset("v0.6.0", "WraeScope_stable.exe", "61")
            ]},
            {"tag_name": "v0.6.0-beta.1", "draft": false, "prerelease": true, "assets": [
                asset("v0.6.0-beta.1", "WraeScope_beta.exe", "59")
            ]}
        ])
        .to_string()
        .into_bytes();
        let bt_st = newer_for(&s, &stable_newer, Channel::Beta, beta_ver(0, 6, 0, 1)).unwrap().unwrap();
        assert_eq!((bt_st.version, bt_st.sha, bt_st.url), (ver(0, 6, 0), [0x60; 32], dl("v0.6.0", "WraeScope.exe")));
        assert_eq!(latest_for(&s, &stable_newer, Channel::Beta).unwrap().unwrap().version, ver(0, 6, 0));
        assert_eq!(detect_channel(std::path::Path::new("WraeScope_beta.exe"), "0.6.0", None), Some(Channel::Beta));

        let next_beta = serde_json::json!([
            {"tag_name": "v0.6.1-beta.1", "draft": false, "prerelease": true, "assets": [
                asset("v0.6.1-beta.1", "WraeScope_beta.exe", "71"),
                asset("v0.6.1-beta.1", "WraeScope.exe", "70")
            ]},
            {"tag_name": "v0.6.0", "draft": false, "prerelease": false, "assets": [
                asset("v0.6.0", "WraeScope.exe", "60"),
                asset("v0.6.0", "WraeScope_stable.exe", "61")
            ]}
        ])
        .to_string()
        .into_bytes();
        let bt_next = newer_for(&s, &next_beta, Channel::Beta, ver(0, 6, 0)).unwrap().unwrap();
        assert_eq!((bt_next.version, bt_next.sha, bt_next.url), (beta_ver(0, 6, 1, 1), [0x71; 32], dl("v0.6.1-beta.1", "WraeScope_beta.exe")));
        assert_eq!(newer_for(&s, &next_beta, Channel::Stable, ver(0, 6, 0)), Ok(None));

        // Запасной выбор WraeScope.exe, если в выпуске лежит только один общий файл
        let fallback_beta = serde_json::json!([
            {"tag_name": "v0.5.15-beta.1", "draft": false, "prerelease": true, "assets": [
                asset("v0.5.15-beta.1", "WraeScope_stable.exe", "aa"),
                asset("v0.5.15-beta.1", "WraeScope.exe", "bb")
            ]}
        ])
        .to_string()
        .into_bytes();
        let fb = latest_for(&s, &fallback_beta, Channel::Beta).unwrap().unwrap();
        assert_eq!((fb.version, fb.sha, fb.url), (beta_ver(0, 5, 15, 1), [0xbb; 32], dl("v0.5.15-beta.1", "WraeScope.exe")));
        assert_eq!(latest_for(&s, &fallback_beta, Channel::Stable), Ok(None));

        // Определение канала по имени файла и плавный перенос старого WraeScope.exe в слот
        assert_eq!(detect_channel(std::path::Path::new("WraeScope_stable.exe"), "0.5.15", None), Some(Channel::Stable));
        assert_eq!(detect_channel(std::path::Path::new("WraeScope_beta.exe"), "0.5.15", None), Some(Channel::Beta));
        assert_eq!(detect_channel(std::path::Path::new("WraeScope.exe"), "0.5.16-beta.1", None), Some(Channel::Beta));
        assert_eq!(detect_channel(std::path::Path::new("WraeScope.exe"), "0.5.15", Some("beta")), Some(Channel::Beta));
        assert_eq!(detect_channel(std::path::Path::new("WraeScope.exe"), "0.5.15", Some("stable")), None);
        assert_eq!(detect_channel(std::path::Path::new("WraeScope.exe"), "0.5.15", None), None);

        let d = dir("channels");
        let legacy = d.join("WraeScope.exe");
        let mut pe = b"MZ".to_vec();
        pe.resize(128, 7);
        std::fs::write(&legacy, &pe).unwrap();
        std::fs::write(d.join("WraeScope_beta.exe.tmp"), b"part").unwrap();
        assert!(!has_channel_exe(&legacy, Channel::Stable) && !has_channel_exe(&legacy, Channel::Beta));
        clean(&legacy);
        assert!(!d.join("WraeScope_beta.exe.tmp").exists());
        sync_slot(&legacy, Channel::Stable, false);
        assert!(has_channel_exe(&legacy, Channel::Stable));
        assert_eq!(std::fs::read(sibling_exe(&legacy, Channel::Stable)).unwrap(), pe);

        // Безопасный откат переключения: битая сумма или нерабочий exe не оставляют мусора и сломанного файла
        let beta_exe = sibling_exe(&legacy, Channel::Beta);
        let mut bad_rel = Release { version: beta_ver(0, 6, 0, 1), url: String::new(), size: pe.len() as u64, sha: Sha256::digest(&pe).into() };
        bad_rel.sha[0] ^= 1;
        assert!(install_beside_in(&beta_exe, &pe, &bad_rel, std::time::Duration::from_millis(200)).is_err());
        assert!(!beta_exe.exists() && !d.join("WraeScope_beta.exe.tmp").exists());
        let broken_rel = Release { version: beta_ver(0, 6, 0, 1), url: String::new(), size: pe.len() as u64, sha: Sha256::digest(&pe).into() };
        assert!(install_beside_in(&beta_exe, &pe, &broken_rel, std::time::Duration::from_millis(500)).is_err());
        assert!(!beta_exe.exists() && !d.join("WraeScope_beta.exe.tmp").exists());
        // При этом соседний Stable остался цел
        assert_eq!(std::fs::read(sibling_exe(&legacy, Channel::Stable)).unwrap(), pe);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn exe_resource_has_the_same_version() {
        let rc = include_str!("../assets/app.rc");
        let base = VERSION.split('-').next().unwrap();
        assert!(rc.contains(&format!("\"{base}\"")) && rc.matches(&format!("{},0\n", base.replace('.', ","))).count() == 2);
    }

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wraescope-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn old_data_moves_to_the_new_name() {
        let d = dir("home");
        std::fs::create_dir_all(d.join("PoE2Overlay/icons")).unwrap();
        std::fs::write(d.join("PoE2Overlay/settings.ini"), "hotkey = F4").unwrap();
        std::fs::write(d.join("PoE2Overlay/icons/a.png"), "x").unwrap();
        std::fs::create_dir_all(d.join("WraeScope.part/junk")).unwrap(); // прерванный перенос
        let h = home(&d);
        assert_eq!(h, d.join("WraeScope"));
        assert_eq!(std::fs::read_to_string(h.join("settings.ini")).unwrap(), "hotkey = F4");
        assert!(h.join("icons/a.png").exists() && !h.join("junk").exists());
        assert!(d.join("PoE2Overlay/settings.ini").exists());
        std::fs::write(h.join("settings.ini"), "новое").unwrap();
        assert_eq!(std::fs::read_to_string(home(&d).join("settings.ini")).unwrap(), "новое");
        // новая папка не создаётся: на её месте файл
        let e = dir("home2");
        std::fs::create_dir_all(e.join("PoE2Overlay")).unwrap();
        std::fs::write(e.join("WraeScope"), "").unwrap();
        assert_eq!(home(&e), e.join("PoE2Overlay"));
        let _ = (std::fs::remove_dir_all(d), std::fs::remove_dir_all(e));
    }

    /// Вместо exe подставные скрипты: хороший, упавший, чужая версия, зависший, не программа.
    #[cfg(unix)]
    #[test]
    fn failed_update_keeps_the_old_program() {
        let d = dir("swap");
        let exe = d.join("WraeScope.exe");
        let files = || std::fs::read_dir(&d).unwrap().count();
        let try_it = |new: &str, spoil: bool| {
            std::fs::write(&exe, "старая").unwrap();
            let mut r = Release { version: ver(0, 5, 0), url: String::new(), size: new.len() as u64, sha: Sha256::digest(new).into() };
            if spoil {
                r.sha[0] ^= 1;
            }
            install_in(&exe, new.as_bytes(), &r, std::time::Duration::from_secs(1))
        };
        for (new, spoil, why) in [
            ("#!/bin/sh\necho ready 0.5.0\ncat\n", true, "сумма"),
            ("#!/bin/sh\nexit 3\n", false, "закрылась"),
            ("#!/bin/sh\necho ready 0.4.0\ncat\n", false, "версия 0.4.0"),
            ("#!/bin/sh\nexec sleep 30\n", false, "не ответила"),
            ("мусор", false, ""),
        ] {
            let e = try_it(new, spoil).err().unwrap();
            assert!(e.contains(why), "{e}");
            assert_eq!(std::fs::read_to_string(&exe).unwrap(), "старая");
            assert_eq!(files(), 1);
        }
        let good = "#!/bin/sh\necho ready 0.5.0\ncat\n";
        assert!(try_it(good, false).is_ok());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), good);
        clean(&exe);
        assert_eq!(files(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}

// ---------------------------------------------------------------- карточка лота
use crate::lot::Lot;

/// Щит с образца пользователя: броня, требования, руны, суммы и «Осквернено» видны, лишних запросов нет.
const LOT_SHIELD: &str = r#"{"w":2,"h":4,"icon":"https://web.poecdn.com/gen/image/abc/shield.png","name":"Doom Ward","baseType":"Vaal Tower Shield","rarity":"Rare","ilvl":77,"identified":true,"corrupted":true,
 "sockets":[{"group":0,"type":"rune"},{"group":1,"type":"rune"}],
 "properties":[{"name":"[Shield|Tower Shield]","values":[],"displayMode":0},{"name":"[Quality]","values":[["+20%",1]],"displayMode":0},{"name":"[Block] chance","values":[["26%",0]],"displayMode":0},{"name":"[Armour]","values":[["1247",1]],"displayMode":0}],
 "requirements":[{"name":"Level","values":[["65",0]],"displayMode":0},{"name":"[Strength|Str]","values":[["91",0]],"displayMode":1}],
 "grantedSkills":[{"name":"Grants Skill","values":[["Raise Shield",25]],"displayMode":0}],
 "runeMods":[{"description":"+15 to [Strength|Strength]"},{"description":"[ShamanOnlyMods|Bonded]: +40 to maximum Life"}],
 "explicitMods":[{"description":"+276 to [Armour]","mods":[{"tier":"P1"}]},{"description":"117% increased [Armour]","mods":[{"tier":"P4"},{"tier":"P1"}]},
  {"description":"+38% to [Resistances|Cold Resistance]","mods":[{"tier":"S2"}]},{"description":"+34% to [Resistances|Lightning Resistance]","mods":[{"tier":"S3"}]},{"description":"+32 to [Strength|Strength]","mods":[{"tier":"S1"}]}],
 "extended":{"ar":1247}}"#;

#[test]
fn lot_card_has_everything() {
    let p = Pack::load();
    let l = Lot::read(&serde_json::from_str(LOT_SHIELD).unwrap());
    assert_eq!(l.class(&p, true), "Ростовой щит");
    assert_eq!((l.icon.as_str(), l.cells, l.sockets, l.ilvl), ("/gen/image/abc/shield.png", (2, 4), 2, 77));
    assert_eq!(l.requires(true), "уровень 65, 91 силы");
    let props: Vec<String> = l.props.iter().map(|x| format!("{}: {}", crate::lot::label(&x.name), x.value)).collect();
    assert_eq!(props, ["Качество: +20%", "Шанс блока: 26%", "Броня: 1247"]);
    assert_eq!(l.totals(true), ["Всего +72% сопротивления стихиям", "Всего +47 к характеристикам"]);
    assert_eq!((l.marks(true), l.mods[3].tier.as_str()), (vec!["Осквернено"], "P4+P1"));
    assert_eq!((l.badge(true), l.badge(false)), (Some("оскв"), Some("corr")));
    // двойное осквернение (doubleCorrupted), освящение, отражение и чистая вещь
    let dbl = Lot::read(&serde_json::json!({"baseType": "Ornate Greaves", "doubleCorrupted": true}));
    assert!(dbl.corrupted && dbl.twice_corrupted);
    assert_eq!((dbl.marks(true), dbl.marks(false)), (vec!["Дважды осквернено"], vec!["Twice Corrupted"]));
    assert_eq!((dbl.badge(true), dbl.badge(false)), (Some("оскв×2"), Some("2×corr")));
    let sanc = Lot::read(&serde_json::json!({"baseType": "Ornate Greaves", "sanctified": true}));
    assert_eq!((sanc.marks(true), sanc.badge(true)), (vec!["Освящено"], Some("освящ")));
    let clean = Lot::read(&serde_json::json!({"baseType": "Ornate Greaves", "identified": true}));
    assert!(clean.marks(true).is_empty() && clean.badge(true).is_none());
    assert_eq!(Lot::skill(&p, &l.skills[0], true), "Поднять щит");
    assert_eq!(Lot::skill(&p, "Level 18 Spark", true), "Искра 18 уровня");
    assert!(l.power(true).is_none());
    // картинку с чужого адреса не берём; пустой ответ ничего не роняет
    assert_eq!(Lot::read(&serde_json::json!({"icon": "https://example.com/gen/image/x.png"})).icon, "");
    assert!(Lot::read(&serde_json::Value::Null).mods.is_empty());
}

/// Гибридный аффикс с двумя строками (например, `P7`: `% физ. урона` + `меткость`) показывается как один `P7`,
/// а не два — и в раскрытом лоте (`Lot`), и по `mod_id` в основной карточке предмета.
#[test]
fn hybrid_mods_show_single_tier_in_lot_and_plan() {
    let p = Pack::load();
    // 1. Клеймор со скриншота: один гибрид P7 (2 строки) + S2 + S3 -> ровно 3 аффикса и один P7
    let claymore = serde_json::json!({
        "baseType": "Claymore",
        "rarity": "Rare",
        "ilvl": 56,
        "explicitMods": [
            {"description": "23% increased [Physical] Damage", "mods": [{"name": "Squire's", "tier": "P7", "level": 11}]},
            {"description": "+30 to [Accuracy|Accuracy] Rating", "mods": [{"name": "Squire's", "tier": "P7", "level": 11}]},
            {"description": "30% reduced [Attributes|Attribute] Requirements", "mods": [{"name": "of the Skilled", "tier": "S2", "level": 52}]},
            {"description": "Causes 59% increased [Stun|Stun] Buildup", "mods": [{"name": "of the Gladiator", "tier": "S3", "level": 58}]}
        ]
    });
    let l = Lot::read(&claymore);
    let tiers: Vec<&str> = l.mods.iter().map(|m| m.tier.as_str()).collect();
    assert_eq!(tiers, ["P7", "S2", "S3"]);
    assert_eq!(l.mods[0].text, "23% increased Physical Damage\n+30 to Accuracy Rating");
    let ru = Lot::say(&p, &l.mods[0].text, true);
    assert!(ru.contains('\n') && ru.contains("физического урона") && ru.contains("меткости"), "{ru}");

    // 2. Реальные мечи из swords.json: разнесённый гибрид (exact[0]) и склеенные статы (exact[7], exact[8]) не плодят дубли P/S
    let v: serde_json::Value = serde_json::from_str(SWORDS).unwrap();
    let count_tags = |l: &Lot| -> (usize, usize) {
        let mut ps = 0;
        let mut ss = 0;
        for m in l.mods.iter().filter(|m| m.part == crate::lot::Part::Affix) {
            for t in m.tier.split('+').filter(|t| !t.is_empty()) {
                if t.starts_with('P') { ps += 1; } else if t.starts_with('S') { ss += 1; }
            }
        }
        (ps, ss)
    };
    for idx in [0usize, 7, 8] {
        let l = Lot::read(&v["exact"]["result"][idx]["item"]);
        assert_eq!(count_tags(&l), (3, 3), "exact[{idx}] tiers: {:?}", l.mods.iter().map(|m| (&m.tier, &m.text)).collect::<Vec<_>>());
    }
    // В exact[0] строки Emperor's объединены вместе под одним P2, хотя между ними стоял Tempered
    let l0 = Lot::read(&v["exact"]["result"][0]["item"]);
    assert!(l0.mods.iter().any(|m| m.tier == "P2" && m.text.contains("69% increased Physical Damage\n+163 to Accuracy Rating")));

    // 3. Два разных свойства "of the Essence" не склеиваются друг с другом
    let two_ess = serde_json::json!({
        "explicitMods": [
            {"description": "+3 to Level of all [Attack] Skills", "mods": [{"name": "of the Essence", "tier": "S1", "level": 72}]},
            {"description": "20% chance to gain Onslaught on Killing Hits with this Weapon", "mods": [{"name": "of the Essence", "tier": "S1", "level": 72}]}
        ]
    });
    assert_eq!(Lot::read(&two_ess).mods.len(), 2);

    // 4. Основная карточка предмета (`parse` + `plan`): обе строки гибрида несут общий `mod_id`
    let bow = parse(&p, samples(EN).into_iter().find(|(n, _)| *n == "RareItem").unwrap().1).unwrap();
    let pl = plan(&p, &bow, 0.1, None);
    let suf_ids: Vec<u16> = pl.rows.iter().filter(|r| r.sect == Sect::Suffix).map(|r| r.mod_id).collect();
    assert_eq!(suf_ids.len(), 2);
    assert!(suf_ids[0] != 0 && suf_ids[0] == suf_ids[1]);
}

/// «Неизвестно» рукописным шрифтом в список не попадает, а настоящие строки без цены остаются.
#[test]
fn book_skips_undiscovered() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let one = |s: &str| {
        let w = line(s, 0.0, 0.0);
        let right = w.last().map_or(0.0, |w| w.x + w.w);
        scan::items(&names, &[w], right - 1.0..right + 1.0).len()
    };
    for s in ["НечСесжно", "Неизвестно", "! Неизвестно", "Неиз вестно", "Нецзвесmно", "Unknown"] {
        assert_eq!(one(s), 0, "{s}");
    }
    for s in ["Уникальный шлем", "Чужая неведомая награда", "Неведомое (1)", "Сфера хаоса (1)"] {
        assert_eq!(one(s), 1, "{s}");
    }
}

/// Лот нашёлся по броне с качеством 20%, а на нём самом написано меньше: карточка показывает только число с качеством.
#[test]
fn lot_shows_numbers_at_full_quality() {
    let shield = |own: &str, ar: f32| Lot::read(&serde_json::json!({"properties": [{"name": "[Armour]", "values": [[own, 1]]}], "extended": {"ar": ar}}));
    let say = |l: Lot| l.value(&l.props[0]);
    assert_eq!(say(shield("982", 1178.0)), "1178");
    // осквернённую вещь и вещь с качеством от 20% trade2 не пересчитывает
    assert_eq!(say(shield("1247", 1247.0)), "1247");
    assert_eq!(say(shield("1300", 0.0)), "1300");
    // настоящий меч с trade2: качество 2%, физический УВС 358, а в поиске 421
    let sword = |dmg: &str, dps: [f32; 3]| {
        let v = serde_json::json!({"properties": [{"name": "[Physical] Damage", "values": [[dmg, 1]]}, {"name": "Attacks per Second", "values": [["1.25", 0]]}], "extended": {"dps": dps[0], "pdps": dps[1], "edps": dps[2]}});
        let l = Lot::read(&v);
        (l.value(&l.props[0]), l.power(true).unwrap().1)
    };
    assert_eq!(sword("198-375", [479.38, 421.25, 58.13]), ("233-441".into(), "479  ·  физ. 421, стихии 58".into()));
    assert_eq!(sword("226-460", [428.75, 428.75, 0.0]), ("226-460".into(), "429".into()));
}

/// У своей вещи одно число, сразу с качеством 20%. Осквернённую и вещь с качеством выше 20% не пересчитываем.
#[test]
fn own_item_counts_quality() {
    let p = Pack::load();
    let armour = |t: &str| {
        let it = parse(&p, t).unwrap();
        let pl = plan(&p, &it, 0.1, None);
        let r = pl.rows.iter().find(|r| r.target == Target::Num("equipment_filters", "ar")).unwrap();
        assert_eq!(r.text, "Armour:");
        (it.armour, r.value.unwrap())
    };
    let raw = SHIELD.replace("Corrupted", "");
    let near = |(own, v): (f32, f32), k: f32| assert!((v / own - k).abs() < 0.002, "{own} {v} {k}");
    near(armour(&raw), 1.0);
    near(armour(&raw.replace("+20%", "+0%")), 1.2);
    near(armour(&raw.replace("+20%", "+10%")), 1.2 / 1.1);
    near(armour(&raw.replace("+20%", "+27%")), 1.0);
    near(armour(&SHIELD.replace("+20%", "+0%")), 1.0);
}

/// Без сети и рынка криты и здоровье отмечаются сразу, а радиус обзора нет. Случайный перекос выборки криты не прячет.
#[test]
fn important_affixes_without_market() {
    let p = Pack::load();
    let ring = "Item Class: Amulets\nRarity: Rare\nX\nGold Amulet\n--------\nItem Level: 81\n--------\n\
        { Prefix Modifier \"A\" (Tier: 3) }\n+120(100-120) to maximum Life\n\
        { Suffix Modifier \"B\" (Tier: 3) }\n30(28-32)% increased Critical Hit Chance\n\
        { Suffix Modifier \"C\" (Tier: 3) }\n30(28-32)% increased Critical Damage Bonus\n\
        { Suffix Modifier \"D\" (Tier: 1) }\n15(13-15)% increased Light Radius\n";
    let it = parse(&p, ring).unwrap();
    let few = Class { hi: 60, lo: 40, stats: vec![(3556824919, 5, 7)], ..Default::default() };
    for class in [None, Some(&few)] {
        let pl = plan(&p, &it, 0.1, class);
        draw(&pl);
        let on = |t: &str| pl.rows.iter().find(|r| r.text.contains(t)).unwrap().on;
        assert!(on("maximum Life") && on("Critical Hit Chance") && on("Critical Damage Bonus") && !on("Light Radius"));
    }
}

/// Проверка на настоящем снимке: RITUAL_SHOT=файл BGRA, RITUAL_W=ширина. cargo test shot -- --ignored --nocapture
#[test]
#[ignore]
fn ritual_shot() {
    let px = std::fs::read(std::env::var("RITUAL_SHOT").unwrap()).unwrap();
    let w: usize = std::env::var("RITUAL_W").unwrap().parse().unwrap();
    let icons = crate::icons::Icons::load();
    let t = std::time::Instant::now();
    let r = icons.read_scan(&crate::icons::Frame { w, h: px.len() / 4 / w, px: &px });
    println!("{:?}", t.elapsed());
    match r {
        crate::icons::Scan::None => println!("окна даров/торговца нет"),
        crate::icons::Scan::OtherVendor => println!("обычный торговец (пропуск)"),
        crate::icons::Scan::Hit(kind, g, v) => {
            println!("{kind:?} {g:?}");
            v.iter().for_each(|s| println!("{} {}x{} {:?}", s.place(), s.w, s.h, s.names));
        }
    }
}

mod ritual {
    use crate::icons::{Frame, Icons, COLS, ROWS};
    use crate::pack::{Ns, Pack};
    use crate::price::Market;
    use crate::uniq::*;
    use serde_json::json;

    const W: usize = 1920;
    const H: usize = 1080;

    /// Окно даров, нарисованное по образцам: тёмные клетки, тонкие линии, синий фон под вещами.
    fn screen(icons: &Icons, things: &[(&str, usize, usize)], grey: bool, lift: f32) -> Vec<u8> {
        let mut px = vec![30u8; W * H * 4];
        let cell = H as f32 * 0.048813;
        let (x0, y0) = (306.6, H as f32 * 0.2468 + lift * cell);
        let mut put = |x: f32, y: f32, c: [f32; 3]| {
            if x >= 0.0 && y >= 0.0 && (x as usize) < W && (y as usize) < H {
                let p = (y as usize * W + x as usize) * 4;
                (0..3).for_each(|i| px[p + i] = c[i].clamp(0.0, 255.0) as u8);
            }
        };
        for y in 0..(ROWS as f32 * cell) as usize {
            for x in 0..(COLS as f32 * cell) as usize {
                put(x0 + x as f32, y0 + y as f32, [4.0; 3]);
            }
        }
        for &(name, c, r) in things {
            let (w, h, at) = icons.sample(name).unwrap();
            let (sx, sy) = ((w as f32 * cell) as usize, (h as f32 * cell) as usize);
            for (x, y) in (0..sy).flat_map(|y| (0..sx).map(move |x| (x, y))) {
                let (l, m, tint) = at((x as f32 + 0.5) / sx as f32, (y as f32 + 0.5) / sy as f32);
                let back = [29.0, 4.0, 4.0];
                let ink = [2, 1, 0].map(|i| l * 255.0 * if grey { 0.55 } else { 1.0 + tint[i] });
                put(x0 + c as f32 * cell + x as f32, y0 + r as f32 * cell + y as f32, [0, 1, 2].map(|i| back[i] * (1.0 - m) + ink[i] * m));
            }
        }
        for i in 0..=COLS {
            (0..(ROWS as f32 * cell) as usize).for_each(|y| put((x0 + i as f32 * cell).round(), y0 + y as f32, [48.0; 3]));
        }
        for i in 0..=ROWS {
            (0..(COLS as f32 * cell) as usize).for_each(|x| put(x0 + x as f32, (y0 + i as f32 * cell).round(), [48.0; 3]));
        }
        px
    }

    fn read(icons: &Icons, px: &[u8]) -> Option<Vec<(String, Vec<String>)>> {
        icons.read(&Frame { w: W, h: H, px }).map(|x| x.1.into_iter().map(|s| (s.place(), s.names)).collect())
    }

    #[test]
    fn rewards_are_read_by_icon() {
        let icons = Icons::load();
        let things = [("Radiant Grief", 0, 0), ("Redbeak", 2, 2), ("Siegebreaker", 0, 7), ("Ventor's Gamble", 0, 6), ("Omen of Gambling", 1, 6), ("Headhunter", 5, 9)];
        for grey in [true, false] {
            let got = read(&icons, &screen(&icons, &things, grey, 0.0)).expect("сетка не найдена");
            for (name, c, r) in things {
                let place = format!("{}{}", (b'A' + c as u8) as char, r + 1);
                assert!(got.iter().any(|g| g.0 == place && g.1 == [name]), "{place} {name}: {got:?}");
            }
            assert_eq!(got.len(), things.len(), "{got:?}");
        }
    }

    /// Настоящие снимки игроков: левые столбцы сетки, остальное дорисовано пустым.
    #[test]
    fn real_shots_are_read() {
        let icons = Icons::load();
        let check = |png: &[u8], h: usize, (left, top): (usize, usize), want: &[(&str, &str)]| {
            let img = crate::png::decode(png).unwrap();
            let (w, cell) = (h * 16 / 9, h as f32 * 0.048813);
            let (x0, y0) = (left as f32, top as f32);
            let shot = (h as f32 * 0.2468).round() as usize - 4; // с этой строки вырезан снимок
            let mut px = vec![4u8; w * h * 4];
            for r in 0..=ROWS {
                (left..left + (COLS as f32 * cell) as usize).for_each(|x| px[((y0 + r as f32 * cell).round() as usize * w + x) * 4..][..3].fill(48));
            }
            for c in 0..=COLS {
                (0..(ROWS as f32 * cell) as usize).for_each(|y| px[((y0 as usize + y) * w + (x0 + c as f32 * cell).round() as usize) * 4..][..3].fill(48));
            }
            for (i, p) in img.px.chunks(4).enumerate() {
                let at = ((shot + i / img.w) * w + left - 4 + i % img.w) * 4;
                px[at..at + 3].copy_from_slice(&[p[2], p[1], p[0]]);
            }
            let got = icons.read(&Frame { w, h, px: &px }).unwrap_or_else(|| panic!("сетка не найдена: {want:?}")).1;
            let got: Vec<(String, String)> = got.into_iter().map(|s| (s.place(), s.names.join("|"))).collect();
            assert_eq!(got.iter().map(|g| (g.0.as_str(), g.1.as_str())).collect::<Vec<_>>(), want);
            // Прогоняем те же 7 реальных скриншотов ритуала через read_any(): торговец не должен их перехватывать.
            let (any_kind, _, _) = icons.read_any(&Frame { w, h, px: &px }).unwrap_or_else(|| panic!("read_any не нашёл ритуал: {want:?}"));
            assert_eq!(any_kind, crate::icons::Kind::Ritual);
        };
        // A1 и A2 отложены: рамка и знак поверх значка; у A3 низ закрыт нашей же плашкой с ценой
        check(include_bytes!("shots/deferred.png"), 1440, (275, 354), &[("A1", "Astramentis"), ("B1", "The Empty Roar"), ("D1", "Hysseg's Claw"), ("F1", "Omen of Refreshment"), ("G1", "Omen of Resurgence"), ("A2", "Omen of Sinistral Crystallisation"), ("F2", "Omen of Gambling"), ("G2", "Omen of Bartering"), ("A3", ""), ("D3", "Omen of Refreshment"), ("E3", "Doomgate"), ("G3", "Omen of Resurgence"), ("A4", "Stone of Lazhwar"), ("D4", "Omen of Gambling"), ("G4", "Omen of Resurgence"), ("A5", "Nightscale"), ("C5", "Lycosidae"), ("G5", "Omen of Resurgence"), ("G6", "Omen of Greater Exaltation"), ("A7", "Idol of the Pharisee"), ("B7", "Omen of Sinistral Exaltation"), ("E7", "Doomgate"), ("A8", "Beetlebite"), ("C9", "The Three Dragons"), ("A10", "Omen of Dextral Exaltation"), ("B10", "Omen of Greater Exaltation")]);
        check(include_bytes!("shots/grey_idol.png"), 1440, (203, 355), &[("A1", "Omen of Sinistral Crystallisation"), ("B1", "Omen of Bartering"), ("A2", "Idol of the Pharisee"), ("B2", "Omen of Gambling"), ("A3", "Omen of Catalysing Exaltation"), ("B3", "Omen of Greater Exaltation"), ("A4", "Dreadfist"), ("A6", "Widowhail"), ("A10", "Omen of Greater Exaltation"), ("B10", "Omen of Refreshment")]);
        check(include_bytes!("shots/grey_ring.png"), 1440, (243, 355), &[("A1", "Hand of Weeping Black"), ("C1", "Coat of Red"), ("A4", "Threaded Light"), ("C4", "Luminous Pace"), ("A7", "Meginord's Girdle"), ("A8", "Beacon of Azis"), ("B8", "Coat of Red"), ("A9", "Omen of Resurgence")]);
        check(include_bytes!("shots/plates.png"), 1440, (245, 353), &[("A1", "Corona of the Red Sun"), ("C1", "Amor Mandragora"), ("A3", "Alkem Eira"), ("C3", "Dunkelhalt"), ("C5", "Omen of Resurgence"), ("A6", "Lycosidae"), ("A10", "Ming's Heart"), ("B10", "Omen of Gambling")]);
        check(include_bytes!("shots/full_hd.png"), 1080, (306, 267), &[("A1", "Radiant Grief"), ("C1", "Leer Cast"), ("A3", "Corona of the Red Sun"), ("C3", "Redbeak"), ("A5", "Crown of the Pale King"), ("A7", "Ligurium Talisman"), ("B7", "Omen of Gambling"), ("A8", "Siegebreaker"), ("A9", "Visage of Ayah")]);
        // под дарами длинная светлая шкала; снимок друга был увеличен, уменьшен обратно
        check(include_bytes!("shots/full_bar.png"), 1080, (280, 267), &[("A1", ""), ("B1", "Ming's Heart"), ("C1", "Doomgate"), ("A2", "Venopuncture"), ("B2", "Omen of Greater Exaltation"), ("A3", "Painter's Servant"), ("A5", "Igniferis"), ("A6", "Doomgate"), ("A10", "Glowswarm")]);
        check(include_bytes!("shots/burning_shield.png"), 1080, (243, 267), &[("A1", "Heartbound Loop"), ("B1", "Omen of Bartering"), ("C1", "Slivertongue"), ("A2", "Sculpted Suffering"), ("A5", "Sculpted Suffering"), ("C5", "Redbeak"), ("A8", "Rise of the Phoenix")]);
    }

    /// Незнакомая вещь называется целиком, а не одной клеткой.
    #[test]
    fn unknown_place_is_named_in_full() {
        let icons = Icons::load();
        let less = icons.without("Rise of the Phoenix");
        let (_, got) = less.read(&Frame { w: W, h: H, px: &screen(&icons, &[("Rise of the Phoenix", 2, 2), ("Omen of Gambling", 6, 2)], false, 0.0) }).unwrap();
        assert_eq!(got.iter().filter(|s| s.names.is_empty()).map(|s| s.span()).collect::<Vec<_>>(), ["C3–D5"]);
    }

    /// Всё, что занимает одну клетку: доступное цветным и недоступное серым. Сетка вмещает по 30 штук за раз.
    #[test]
    fn every_small_icon_is_read() {
        let icons = Icons::load();
        let small: Vec<&str> = icons.sizes().filter(|s| (s.1, s.2) == (1, 1)).map(|s| s.0).collect();
        assert!(small.len() > 500 && small.contains(&"Idol of the Pharisee") && small.contains(&"An Audience with the King"));
        let mut lost = vec![];
        for part in small.chunks(30) {
            let things: Vec<_> = part.iter().enumerate().map(|(i, n)| (*n, i % 6 * 2, i / 6 * 2)).collect();
            for grey in [true, false] {
                let got = read(&icons, &screen(&icons, &things, grey, 0.0)).expect("сетка не найдена");
                for (n, c, r) in &things {
                    let place = format!("{}{}", (b'A' + *c as u8) as char, r + 1);
                    let names = got.iter().find(|g| g.0 == place).map(|g| g.1.clone()).unwrap_or_default();
                    if !names.contains(&n.to_string()) {
                        lost.push((n.to_string(), grey, names));
                    }
                }
            }
        }
        println!("{} из {}: {lost:?}", lost.len(), small.len() * 2);
        // у сущностей отличается только знак посередине: часть остаётся без ответа, но уники и предзнаменования узнаются все
        assert!(lost.iter().filter(|l| !l.2.is_empty()).count() <= 1, "приняты за другое");
        assert!(lost.len() * 20 < small.len() * 2 && lost.iter().all(|l| icons.sizes().any(|s| s.0 == l.0 && s.3)));
    }

    /// Большая вещь, которой нет в базе, остаётся незнакомой, а не распадается на руны и валюту.
    #[test]
    fn unknown_big_thing_is_not_split_into_goods() {
        let icons = Icons::load();
        let big: Vec<&str> = icons.sizes().filter(|s| s.1 * s.2 >= 4).map(|s| s.0).enumerate().filter(|(i, n)| i % 8 == 0 || ["Ghostmarch", "Fairgraves' Curse"].contains(n)).map(|x| x.1).collect(); // вся база занимает минуту
        let goods: std::collections::HashSet<&str> = icons.sizes().filter(|s| s.3).map(|s| s.0).collect();
        let mut wrong = vec![];
        for n in &big {
            let got = read(&icons.without(n), &screen(&icons, &[(n, 2, 2)], false, 0.0)).expect("сетка не найдена");
            wrong.extend(got.into_iter().filter(|g| g.1.iter().any(|x| goods.contains(x.as_str()))).map(|g| (n.to_string(), g)));
        }
        println!("{} из {}: {wrong:?}", wrong.len(), big.len());
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn grey_twins_are_not_guessed() {
        let icons = Icons::load();
        let things = [("Omen of Corruption", 3, 3)];
        let grey = read(&icons, &screen(&icons, &things, true, 0.0)).unwrap();
        assert!(grey[0].1.contains(&"Omen of Corruption".to_string()) && grey[0].1.contains(&"Omen of Dextral Annulment".to_string()), "{grey:?}");
        let colour = read(&icons, &screen(&icons, &things, false, 0.0)).unwrap();
        assert_eq!(colour[0].1, ["Omen of Corruption"]);
    }

    #[test]
    fn other_windows_are_not_ritual() {
        let icons = Icons::load();
        assert!(read(&icons, &vec![30u8; W * H * 4]).is_none());
        // такая же сетка на две трети клетки ниже — это тайник
        assert!(read(&icons, &screen(&icons, &[("Redbeak", 2, 2)], false, 0.66)).is_none());
        assert!(icons.read(&Frame { w: 100, h: 100, px: &[0; 40000] }).is_none());
    }

    /// У тайника клетки продолжаются ниже, а край шкалы под дарами даёт только одну ровную линию.
    #[test]
    fn line_below_is_not_more_cells() {
        let icons = Icons::load();
        let mut px = screen(&icons, &[("Redbeak", 2, 2)], false, 0.0);
        let (cell, y0) = (H as f32 * 0.048813, H as f32 * 0.2468);
        let x0 = icons.read(&Frame { w: W, h: H, px: &px }).unwrap().0.x;
        let across = (y0 + 11.0 * cell).round() as usize;
        (x0 as usize..(x0 + 12.0 * cell) as usize).for_each(|x| px[(across * W + x) * 4..][..3].fill(48));
        assert!(read(&icons, &px).is_some());
        for c in 0..=12 {
            let x = (x0 + c as f32 * cell).round() as usize;
            ((y0 + 10.0 * cell) as usize..across).for_each(|y| px[(y * W + x) * 4..][..3].fill(48));
        }
        assert!(read(&icons, &px).is_none());
    }

    /// Сумка персонажа: пять нижних рядов той же сетки, сверху гладкая стена.
    #[test]
    fn bag_is_not_ritual() {
        let icons = Icons::load();
        let mut px = screen(&icons, &[("Omen of Corruption", 10, 5), ("Redbeak", 2, 6)], false, 0.0);
        let top = (H as f32 * (0.2468 + 5.0 * 0.048813)) as usize - 2;
        px[..top * W * 4].fill(30);
        assert!(read(&icons, &px).is_none());
    }

    #[test]
    fn list_opens_only_over_an_empty_place() {
        use crate::icons::{under, under_kind, Kind, Under};
        let icons = Icons::load();
        let px = screen(&icons, &[("Omen of Corruption", 10, 5)], false, 0.0);
        let f = Frame { w: W, h: H, px: &px };
        let (g, _) = icons.read(&f).unwrap();
        let at = |c: f32, r: f32| under(&f, &g, g.x + c * g.cell, g.y + r * g.cell);
        assert_eq!([at(10.5, 5.5), at(3.5, 5.5), at(6.0, -2.0), at(6.0, 11.0), at(20.0, 5.0), at(-3.0, 5.0)], [Under::Item, Under::Window, Under::Window, Under::Window, Under::Away, Under::Away]);
        let vat = |c: f32, r: f32| under_kind(&f, &g, Kind::Vendor, g.x + c * g.cell, g.y + r * g.cell);
        assert_eq!([vat(3.5, 10.5), vat(6.0, 12.0), vat(6.0, 15.0)], [Under::Window, Under::Window, Under::Away]);
    }

    #[test]
    fn vendor_12x11_is_read_and_distinguished() {
        use crate::icons::{Kind, VENDOR_ROWS};
        let icons = Icons::load();
        let cell = H as f32 * 0.048_611;
        let (x0, y0) = (311.27f32, H as f32 * 0.255_25);
        let make_vendor = |things: &[(&str, usize, usize)], extra_row_walls: bool| {
            let mut px = vec![30u8; W * H * 4];
            let mut put = |x: f32, y: f32, c: [f32; 3]| {
                if x >= 0.0 && y >= 0.0 && (x as usize) < W && (y as usize) < H {
                    let p = (y as usize * W + x as usize) * 4;
                    (0..3).for_each(|i| px[p + i] = c[i].clamp(0.0, 255.0) as u8);
                }
            };
            let rows_drawn = if extra_row_walls { VENDOR_ROWS + 1 } else { VENDOR_ROWS };
            for y in 0..(rows_drawn as f32 * cell) as usize {
                for x in 0..(COLS as f32 * cell) as usize {
                    put(x0 + x as f32, y0 + y as f32, [4.0; 3]);
                }
            }
            for &(name, c, r) in things {
                let (w, h, at) = icons.sample(name).unwrap();
                let (sx, sy) = ((w as f32 * cell) as usize, (h as f32 * cell) as usize);
                for (x, y) in (0..sy).flat_map(|y| (0..sx).map(move |x| (x, y))) {
                    let (l, m, tint) = at((x as f32 + 0.5) / sx as f32, (y as f32 + 0.5) / sy as f32);
                    let back = [25.0, 4.0, 4.0];
                    let ink = [2, 1, 0].map(|i| l * 255.0 * (1.0 + tint[i]));
                    put(x0 + c as f32 * cell + x as f32, y0 + r as f32 * cell + y as f32, [0, 1, 2].map(|i| back[i] * (1.0 - m) + ink[i] * m));
                }
            }
            for i in 0..=COLS {
                (0..(rows_drawn as f32 * cell) as usize).for_each(|y| put((x0 + i as f32 * cell).round(), y0 + y as f32, [48.0; 3]));
            }
            for i in 0..=VENDOR_ROWS {
                (0..(COLS as f32 * cell) as usize).for_each(|x| put(x0 + x as f32, (y0 + i as f32 * cell).round(), [48.0; 3]));
            }
            px
        };

        // Окно торговца 12×11 (с предметом в 11-й строке) распознаётся именно как Kind::Vendor.
        let things = [("Gatecrasher", 0, 0), ("Crest of Ardura", 2, 0), ("Beacon of Azis", 2, 10)];
        let px = make_vendor(&things, false);
        let (kind, _, got) = icons.read_any(&Frame { w: W, h: H, px: &px }).expect("торговец не найден");
        assert_eq!(kind, Kind::Vendor);
        for (name, c, r) in things {
            let place = format!("{}{}", (b'A' + c as u8) as char, r + 1);
            assert!(got.iter().any(|g| g.place() == place && g.names == [name]), "{place} {name}: {got:?}");
        }

        // Тайник 12×12 (даже без нижней горизонтальной линии) не принимается за торговца.
        let stash = make_vendor(&things, true);
        assert!(icons.read_any(&Frame { w: W, h: H, px: &stash }).is_none());

        // Обычный торговец 12×11 (пустой или меньше 3 узнанных уников) возвращает Scan::OtherVendor, не откатываясь к ритуалу.
        assert!(matches!(icons.read_scan(&Frame { w: W, h: H, px: &make_vendor(&[], false) }), crate::icons::Scan::OtherVendor));
        assert!(matches!(icons.read_scan(&Frame { w: W, h: H, px: &make_vendor(&things[..2], false) }), crate::icons::Scan::OtherVendor));
        assert!(icons.read_any(&Frame { w: W, h: H, px: &make_vendor(&[], false) }).is_none());
        assert!(icons.read_any(&Frame { w: W, h: H, px: &make_vendor(&things[..2], false) }).is_none());

        // Обычное окно ритуала 12×10 распознаётся именно как Kind::Ritual.
        let rpx = screen(&icons, &[("Redbeak", 2, 2), ("Omen of Gambling", 1, 6)], false, 0.0);
        let (rkind, _, _) = icons.read_any(&Frame { w: W, h: H, px: &rpx }).expect("ритуал не найден");
        assert_eq!(rkind, Kind::Ritual);
    }

    /// Список для сайта (data/uniques.json в Wraeclast-Market): UNIQUES_OUT=файл cargo test uniques_for_site -- --ignored
    #[test]
    #[ignore]
    fn uniques_for_site() {
        let pack = Pack::load();
        let mut names: Vec<String> = Icons::load().names().filter(|n| pack.item(Ns::Unique, n).is_some()).map(str::to_string).collect();
        names.sort();
        names.dedup();
        let of = |b: i8| {
            let mut v: Vec<String> = pack.all_stats().into_iter().map(|o| pack.stat_at(o)).filter(|s| s.better == b).flat_map(|s| s.ids.split(' ').filter(|i| i.starts_with("explicit.") || i.starts_with("implicit.")).map(str::to_string).collect::<Vec<_>>()).collect();
            v.sort();
            v.dedup();
            v
        };
        // чем платят на trade2: код валюты и её название на бирже
        let tags: std::collections::BTreeMap<&str, &str> = pack.entries().filter(|e| e.ns == Ns::Item && !e.tag.is_empty() && e.category == "Currency").map(|e| (e.tag, e.en)).collect();
        let mut usual_sockets: std::collections::BTreeMap<&str, i8> = std::collections::BTreeMap::new();
        for name in &names {
            if let Some(u) = pack.item(Ns::Unique, name) {
                let s = match u.en {
                    "Eshtera's Path" | "Safrin's Resolve" | "Zaida's Longevity" => 1,
                    "Darkness Enthroned" | "Mahuxotl's Machination" => 2,
                    "Serle's Grit" => 3,
                    "Morior Invictus" | "Greymake" | "The Bringer of Rain" => 4,
                    "Tabula Rasa" | "Atziri's Splendour" | "Skin of the Loyal" => 6,
                    _ => {
                        let cat = if !u.unique_base.is_empty() {
                            pack.item(Ns::Item, u.unique_base).map(|e| e.category).unwrap_or(u.category)
                        } else {
                            u.category
                        };
                        crate::uniq::category_usual_sockets(cat)
                    }
                };
                if s >= 0 {
                    usual_sockets.insert(name.as_str(), s);
                }
            }
        }
        std::fs::write(
            std::env::var("UNIQUES_OUT").unwrap(),
            serde_json::to_string_pretty(&json!({"names": names, "less_is_better": of(-1), "any_is_fine": of(0), "currency": tags, "usual_sockets": usual_sockets})).unwrap(),
        )
        .unwrap();
    }

    /// Уники, которых нет в Exiled Exchange 2 или у которых там имя с ошибкой (tools/uniques_extra.json).
    #[test]
    fn missing_uniques_are_added() {
        let pack = Pack::load();
        let en = |n: &str| pack.item(Ns::Unique, n).map(|e| (e.en, e.unique_base));
        assert_eq!(en("Незваный гость"), Some(("Gatecrasher", "Sturdy Crossbow")));
        assert_eq!(en("Осколок Лоратты").unwrap().0, "Splinter of Lorrata");
        assert_eq!(en("Воин дорог").unwrap().0, "The Road Warrior");
        assert_eq!(en("Барнабас").unwrap().0, "Byrnabas");
        let icons = Icons::load();
        let have: std::collections::HashSet<&str> = icons.names().collect();
        let extra: serde_json::Value = serde_json::from_str(include_str!("../tools/uniques_extra.json")).unwrap();
        for u in extra.as_array().unwrap() {
            let (name, was) = (u["en"].as_str().unwrap(), u["was"].as_str().unwrap_or("-"));
            assert!(have.contains(name) && !have.contains(was) && en(name).unwrap().0 == name, "{name}");
        }
    }

    #[test]
    fn every_icon_has_a_name() {
        let pack = Pack::load();
        let lost: Vec<String> = Icons::load().names().filter(|n| pack.item(Ns::Unique, n).or(pack.item(Ns::Item, n)).is_none()).map(str::to_string).collect();
        assert!(lost.is_empty(), "{lost:?}");
    }

    fn market() -> Market {
        Market::from_site(br#"{"league":"L","latest_epoch":1,"items":[{"name":"Divine Orb","price_ex":300},{"name":"Omen of Corruption","price_ex":5},{"name":"Omen of Dextral Annulment","price_ex":90}]}"#).unwrap()
    }

    #[test]
    fn quotes_survive_the_file() {
        let q = |low, when, draft| Quote { low, high: low * 2.0, varied: false, when, draft, v2: None };
        let mut a = Quotes::default();
        a.put("L", "Redbeak", q(1.0, 1000, false));
        a.put("L", "Leer Cast", q(2.0, 1000, true));
        let mut b = Quotes::load(&a.save());
        assert_eq!((b.get("L", "Redbeak", 1000), b.get("L", "Leer Cast", 1000)), (Some(&q(1.0, 1000, false)), Some(&q(2.0, 1000, true))));
        assert!(b.get("M", "Redbeak", 1000).is_none() && b.get("L", "Redbeak", 999 + FRESH).is_some() && b.get("L", "Redbeak", 1000 + FRESH).is_none());
        let mut site = Quotes::default();
        site.put("L", "Redbeak", q(5.0, 900, false));
        site.put("L", "Leer Cast", q(7.0, 2000, false));
        b.merge(site, 2000);
        assert_eq!((b.get("L", "Redbeak", 2000).unwrap().low, b.get("L", "Leer Cast", 2000).unwrap().low), (1.0, 7.0));
        assert_eq!(Quotes::load("<html>").len(), 0);
        assert_eq!(Quotes::load("P2UNIQ1\nL\tX\t1\tNaN\t2\t0\nмусор\n").len(), 0);
    }

    #[test]
    fn list_puts_the_promising_first() {
        let pack = Pack::load();
        let seen = |names: &[&str], col| crate::icons::Seen { col, row: 0, w: 1, h: 1, names: names.iter().map(|s| s.to_string()).collect() };
        let things = [seen(&["Redbeak"], 0), seen(&["Ventor's Gamble"], 1), seen(&["Omen of Corruption", "Omen of Dextral Annulment"], 2), seen(&[], 3), seen(&["Leer Cast"], 4)];
        let mut q = Quotes::default();
        q.put("L", "Redbeak", Quote { low: 25.0, high: 25.0, when: 5, ..Default::default() });
        q.put("L", "Ventor's Gamble", Quote { low: 1.0, high: 1000.0, when: 5, ..Default::default() });
        let r = rewards(&pack, &market(), &q, "L", &things, 5);
        assert_eq!(r.iter().map(|r| r.place.as_str()).collect::<Vec<_>>(), ["C1", "B1", "A1", "E1"]);
        // у неотличимых значков цены не смешиваются
        assert_eq!(r[0].guesses.iter().map(|g| g.price).collect::<Vec<_>>(), [Some((5.0, 5.0)), Some((90.0, 90.0))]);
        assert_eq!((r[1].guesses[0].price, r[3].guesses[0].price), (Some((1.0, 1000.0)), None));
        assert_eq!((r[1].guesses[0].days, rewards(&pack, &market(), &q, "L", &things, 5 + 5 * 86400)[1].guesses[0].days), (0, 5));
    }

    #[test]
    fn button_asks_only_what_is_missing() {
        let pack = Pack::load();
        let seen = |names: &[&str]| crate::icons::Seen { col: 0, row: 0, w: 1, h: 1, names: names.iter().map(|s| s.to_string()).collect() };
        let things = [seen(&["Sculpted Suffering"]), seen(&["Sculpted Suffering"]), seen(&["Slivertongue"]), seen(&["Redbeak"]), seen(&["Omen of Corruption"]), seen(&[])];
        let mut q = Quotes::default();
        q.put("L", "Redbeak", Quote { low: 1.0, high: 2.0, when: 5, draft: true, ..Default::default() });
        assert_eq!(unpriced(&pack, &q, "L", &things, 5), ["Sculpted Suffering", "Slivertongue"]);

        let lot = |ex: Option<f32>, i: usize| crate::price::Listing { ex, seller: format!("s{i}"), ..Default::default() };
        let many: Vec<_> = (0..10).map(|i| lot(Some(30.0 + i as f32), i)).collect();
        let (s, tell) = found("Slivertongue", &many, 100).unwrap();
        assert_eq!((s.price, s.rolled, tell), (32.25, false, true));
        assert!(!found("Slivertongue", &many[..1], 1).unwrap().1);
        assert!(found("Slivertongue", &[lot(None, 0)], 1).is_none());
        // никто не продаёт: второй раз кнопка об этой вещи не спросит
        let (s, tell) = found("Slivertongue", &[], 0).unwrap();
        q.learn("L", &s, 5);
        assert!(!tell && unpriced(&pack, &q, "L", &things, 5) == ["Sculpted Suffering"]);
        let r = rewards(&pack, &market(), &q, "L", &things[2..3], 5);
        assert!(r[0].guesses[0].unsold && !r[0].guesses[0].draft && r[0].guesses[0].price.is_none());
    }

    #[test]
    fn button_spends_one_search_per_item() {
        let (h, mut d) = (super::Fake::new(0), crate::trade::Desk::default());
        assert!(d.next(std::time::Instant::now()).is_zero());
        let f = d.named(&h, "L", "Slivertongue").unwrap();
        assert!(!f.list.is_empty());
        let log = h.log.borrow();
        assert_eq!(log.len(), 2); // один поиск и одна страница лотов
        assert!(log[0].1.contains(r#""name":"Slivertongue""#) && log[0].1.contains("securable"));
        let now = std::time::Instant::now();
        assert!(!d.next(now).is_zero() && d.next(now + std::time::Duration::from_millis(2600)).is_zero());
    }

    /// Проверка кольца игроком: `on` — отметить строку свойства.
    fn check(on: bool, relaxed: u8, lots: usize, edit: impl Fn(&mut crate::eval::Plan, &mut crate::eval::Shop)) -> Option<Sight> {
        check_roll(75, on, relaxed, lots, edit)
    }
    fn check_roll(roll: u32, on: bool, relaxed: u8, lots: usize, edit: impl Fn(&mut crate::eval::Plan, &mut crate::eval::Shop)) -> Option<Sight> {
        let pack = Pack::load();
        let e = pack.item(Ns::Unique, "Ventor's Gamble").unwrap();
        let text = format!("Item Class: Rings\nRarity: Unique\n{}\nGold Ring\n--------\nItem Level: 80\n--------\n{{ Unique Modifier }}\n+{roll}(0-80) to maximum Life\n", e.en);
        let item = crate::parse::parse(&pack, &text).unwrap();
        assert_eq!(item.unique_en.as_deref(), Some("Ventor's Gamble"));
        let mut plan = crate::eval::plan(&pack, &item, 10.0, None);
        let mut shop = crate::eval::Shop { status: "securable", ..Default::default() };
        plan.rows.iter_mut().filter(|r| matches!(r.target, crate::eval::Target::Stat(_))).for_each(|r| r.on = on);
        edit(&mut plan, &mut shop);
        let list = (0..lots)
            .map(|i| crate::price::Listing { ex: Some(30.0 + i as f32), currency: "exalted".into(), seller: format!("s{i}"), ..Default::default() })
            .collect();
        let mut found = crate::trade::Found::default();
        (found.total, found.list, found.relaxed) = (lots as u64, list, relaxed);
        sight(&plan, &item, &shop, &found, None)
    }

    #[test]
    fn only_honest_prices_are_shared() {
        let none = |_: &mut crate::eval::Plan, _: &mut crate::eval::Shop| {};
        let s = check(false, 0, 20, none).unwrap();
        assert_eq!((s.name.as_str(), s.price, s.rolled, s.clean), ("Ventor's Gamble", 32.25, false, true));
        assert!(check(true, 0, 20, none).unwrap().rolled);
        assert!(!check(true, 2, 20, none).unwrap().rolled); // нашли только по имени
        assert_eq!(check_roll(45, true, 0, 20, none), None); // средняя вещь: её цена не обычная и не удачная
        assert!(!check_roll(10, true, 0, 20, none).unwrap().rolled); // слабая: это и есть обычная цена
        assert_eq!(check(true, 1, 20, none), None);
        assert_eq!(check(false, 0, 1, none), None);
        assert_eq!(check(false, 0, 20, |_, s| s.listed = "1week"), None);
        assert_eq!(check(false, 0, 20, |_, s| s.currency = "divine"), None);
        let v: serde_json::Value = serde_json::from_str(&letter("L", &[s], &["Redbeak".into()])).unwrap();
        assert_eq!(v, json!({"league": "L", "seen": [{"name": "Ventor's Gamble", "price": 32.25, "rolled": false, "clean": true}], "want": ["Redbeak"]}));
    }

    #[test]
    fn own_checks_fill_the_list() {
        let mut q = Quotes::default();
        let s = |price, rolled| Sight { name: "Redbeak".into(), price, rolled, clean: false };
        let mut see = |x| {
            q.learn("L", &x, 5);
            q.get("L", "Redbeak", 5).map(|q| (q.low, q.high, q.draft))
        };
        assert_eq!(see(s(900.0, true)), None);
        assert_eq!(see(s(30.0, false)), Some((30.0, 30.0, true)));
        assert_eq!(see(s(500.0, true)), Some((30.0, 500.0, true)));
        assert_eq!(see(s(40.0, false)), Some((40.0, 500.0, true)));
    }
}

/// «Астраментис» из отзыва игрока: 0,72 разброса раньше считалось неудачным числом, и искали только по «+7» базы.
fn astramentis(base: u32, all: u32) -> String {
    format!("Item Class: Amulets\nRarity: Unique\nAstramentis\nStellar Amulet\n--------\nRequires: Level 24\n--------\nItem Level: 81\n--------\n{{ Implicit Modifier — Attribute }}\n+{base}(5-7) to all Attributes\n--------\n{{ Unique Modifier — Attribute }}\n+{all}(50-100) to all Attributes\n{{ Unique Modifier — Physical, Attack }}\n-4 Physical Damage taken from Attack Hits\n")
}
#[test]
fn unique_attributes_are_one_sum() {
    let p = Pack::load();
    let (it, mut pl) = unique_plan(&p, &astramentis(7, 86));
    draw(&pl);
    // (7 + 86) × 3 = 279, разброс 165..321
    assert_eq!(picked(&pl), [(279.0, Some(263.0), None)]);
    let sum = pl.rows.iter().find(|r| r.is_sum()).unwrap();
    assert_eq!(sum.roll, Some(Roll { lo: 165.0, hi: 321.0 }));
    assert!(pl.rows.iter().filter(|r| r.text.contains("to all Attributes")).all(|r| r.merged && !r.on));
    pl.range(Preset::Exact);
    let f = |l| pl.query(&it, &Shop::default(), l)["query"]["stats"][0]["filters"].clone();
    assert_eq!(f(0)[0]["id"], "explicit.stat_3441651621"); // постоянное «−4 урона»
    assert_eq!(f(0)[1], serde_json::json!({"id": "pseudo.pseudo_total_attributes", "value": {"min": 279}}));
    assert_eq!(f(1)[0]["value"]["min"], 240); // мягче: четверть разброса
    assert_eq!(f(2), serde_json::json!([]));

    // слабое число тоже отмечено, а сумма из одной строки не нужна
    assert_eq!(picked(&unique_plan(&p, &astramentis(5, 52)).1), [(171.0, Some(165.0), None)]);
    let (_, one) = unique_plan(&p, &spark(56, 26));
    assert!(!one.rows.iter().any(|r| r.is_sum()));
}

/// Мягкий поиск: слабые числа не помогают набрать половину, иначе подошла бы любая вещь.
#[test]
fn unique_softer_search() {
    let p = Pack::load();
    let (it, pl) = unique_plan(&p, &spark(68, 21));
    let q = pl.query(&it, &Shop::default(), 1);
    let f = q["query"]["stats"][0]["filters"].as_array().unwrap();
    assert_eq!((f.len(), f[0]["value"]["min"].as_i64()), (1, Some(61)));
    let q = unique_plan(&p, &spark(68, 28)).1.query(&it, &Shop::default(), 1);
    assert_eq!((q["query"]["stats"][0]["type"].as_str(), q["query"]["stats"][0]["value"]["min"].as_i64()), (Some("count"), Some(1)));
}

mod tags {
    use crate::price::Market;
    use crate::scan::{best, price, Found};
    use crate::tags::{book, ritual};
    use crate::uniq::{Guess, Reward};

    fn market() -> Market {
        Market::from_site(br#"{"league":"L","latest_epoch":1,"items":[{"name":"Divine Orb","price_ex":300},{"name":"Vaal Orb","price_ex":4.07},{"name":"Artificer's Orb","price_ex":0.29}]}"#).unwrap()
    }

    fn reward(at: (usize, usize, usize, usize), prices: &[Option<(f32, f32)>]) -> Reward {
        Reward { place: String::new(), at, guesses: prices.iter().map(|p| Guess { name: "x".into(), price: *p, ..Default::default() }).collect(), each: false }
    }

    #[test]
    fn plates_sit_on_their_items() {
        let list = [
            reward((0, 0, 2, 2), &[Some((40.0, 900.0))]),
            reward((2, 0, 1, 1), &[Some((40.0, 250.0))]),
            reward((3, 0, 1, 1), &[Some((0.674, 0.674))]),
            reward((4, 0, 1, 1), &[Some((5.0, 5.0)), Some((90.0, 90.0))]),
            reward((5, 0, 1, 1), &[None]),
            reward((6, 1, 1, 1), &[Some((1.0, 250.0))]),
        ];
        let t = ritual(&list, &[(7, 9)], &market(), (100.0, 200.0, 70.0));
        let text = |i: usize| t[i].lines.iter().map(|l| format!("{} {}", l.0, l.1)).collect::<Vec<_>>().join(" / ");
        assert_eq!(text(0), "40 ex / –3 div");
        assert_eq!(text(1), "40–250 ex");
        assert_eq!(text(2), "0,67 ex");
        assert_eq!((text(3), text(4), text(6)), ("? ".into(), "? ".into(), "? ".into()));
        assert_eq!(text(5), "1–250 ex");
        let short = |v: f32| ritual(&[reward((0, 0, 1, 1), &[Some((v, v))])], &[], &Market::default(), (0.0, 0.0, 70.0))[0].lines[0].0.clone();
        assert_eq!([0.001, 0.0458, 0.5, 5.04, 9.97, 100.0, 1000.0, 2360.0, 20000.0].map(short), ["<0,01", "0,05", "0,5", "5", "10", "100", "1к", "2,4к", "20к"]);
        assert_eq!((t[0].on, t[6].on), ((100.0, 200.0, 140.0, 140.0), (590.0, 830.0, 70.0, 70.0)));
        assert_eq!(t.iter().map(|t| t.best).collect::<Vec<_>>(), [true, false, false, false, false, false, false]);
        // draft на широком диапазоне тоже помечается `+` (на 1×1 переносится на две строки, на 2×1 — в одну).
        let mut draft_wide = reward((0, 0, 1, 1), &[Some((40.0, 250.0))]);
        draft_wide.guesses[0].draft = true;
        let dt = ritual(&[draft_wide], &[], &market(), (0.0, 0.0, 70.0));
        assert_eq!((dt[0].lines[0].0.as_str(), dt[0].lines[1].0.as_str()), ("40", "–250+"));
        let mut draft_2x1 = reward((0, 0, 2, 1), &[Some((40.0, 250.0))]);
        draft_2x1.guesses[0].draft = true;
        let dt2 = ritual(&[draft_2x1], &[], &market(), (0.0, 0.0, 70.0));
        assert_eq!(dt2[0].lines[0].0, "40–250+");
    }

    #[test]
    fn rewards_use_v2_and_per_guess_flags() {
        use crate::icons::Seen;
        use crate::pack::Pack;
        use crate::uniq::{rewards, Quote, QuoteV2, Quotes};
        let pack = Pack::load();
        let now = 200 * 3600u64;
        let mut q = Quotes::default();
        // Redbeak: дорогой P2UNIQ2 с малым числом лотов (total=3), сдвигом дивайна (200 -> 300) и возрастом 70 ч (> 60 ч).
        q.put(
            "L",
            "Redbeak",
            Quote {
                low: 200.0,
                high: 400.0,
                varied: false,
                when: now - 70 * 3600,
                draft: true,
                v2: Some(QuoteV2 { checked: now - 70 * 3600, snap_div: 200.0, total: 3, ..Default::default() }),
            },
        );
        // Ventor's Gamble: свежий полный P2UNIQ1 рядом с Redbeak в неоднозначной паре.
        q.put("L", "Ventor's Gamble", Quote { low: 50.0, high: 50.0, varied: false, when: now - 3600, draft: false, v2: None });
        let seen = [Seen { col: 0, row: 0, w: 1, h: 1, names: vec!["Redbeak".into(), "Ventor's Gamble".into()] }];
        let out = rewards(&pack, &market(), &q, "L", &seen, now);
        assert_eq!(out.len(), 1);
        let g0 = &out[0].guesses[0];
        let g1 = &out[0].guesses[1];
        assert!(g0.draft && g0.thin && g0.days >= 2, "Redbeak flags: {g0:?}");
        assert!(g0.price.unwrap().0 > 200.0 && g0.price.unwrap().1 > 400.0, "div_ramp must scale up: {:?}", g0.price);
        assert!(!g1.draft && !g1.thin && g1.days == 0 && g1.price == Some((50.0, 50.0)), "Ventor's Gamble must stay isolated: {g1:?}");
    }

    #[test]
    fn book_marks_the_best_row() {
        let row = |en: &str, count, y, unsure| Found { en: en.into(), name: en.into(), count, unsure, counted: !unsure, x: 0.0, y, h: 20.0 };
        let rows = [row("Artificer's Orb", 2, 100.0, false), row("Vaal Orb", 3, 150.0, false), row("", 1, 200.0, false), row("Vaal Orb", 1, 250.0, true)];
        let list = price(&market(), &rows, |_| None);
        let t = book(&list, &market(), best(&list).and_then(|i| list[i].total()), (65.0, 115.0, 650.0));
        assert_eq!(t.iter().map(|t| (t.lines[0].0.as_str(), t.on.1, t.best)).collect::<Vec<_>>(), [("0,58", 215.0, false), ("12", 265.0, true), ("4,1+", 365.0, false)]);
        // самая выгодная строка осталась выше, в прокрученной части: ложно никого не выделяем
        assert!(book(&list, &market(), Some(50.0), (0.0, 0.0, 1.0)).iter().all(|t| !t.best));
    }
}

#[test]
fn price_is_what_the_typical_unit_sold_for() {
    // омен азарта: 409 штук за 78 хаоса и 1154 за 778 возвышения
    let id = |s: &str| format!("Metadata/Items/Currency/{s}");
    let pair = |a: &str, x: u32, b: &str, y: u32| serde_json::json!({"league": "L", "market_id": format!("{}|{}", id(a), id(b)), "market_pair": [id(a), id(b)], "volume_traded": {id(a): x, id(b): y}});
    let (ex, div, chaos, omen) = ("CurrencyAddModToRare", "CurrencyModValues", "CurrencyRerollRare", "OmenGambleNoGoldCost");
    let price = |mut pairs: Vec<serde_json::Value>| {
        pairs.extend([pair(ex, 290000, div, 1000), pair(ex, 13000, chaos, 1000)]);
        Market::from_ggg(&Pack::load(), serde_json::json!({"markets": pairs}).to_string().as_bytes(), "L", 1).unwrap().get("Omen of Gambling").unwrap()
    };
    let one = price(vec![pair(chaos, 78, omen, 409), pair(omen, 1154, ex, 778)]);
    assert!((0.67..1.1).contains(&one), "{one}");
    // почти поровну: перевес в несколько штук цену не переключает
    let (a, b) = (price(vec![pair(chaos, 222, omen, 1318), pair(omen, 1302, ex, 1029)]), price(vec![pair(chaos, 219, omen, 1302), pair(omen, 1318, ex, 1042)]));
    assert!((a / b - 1.0).abs() < 0.02, "{a} {b}");
    // дорогая вещь: одна дешёвая продажа почти не влияет
    assert!(price(vec![pair(div, 600, omen, 40), pair(omen, 1, ex, 700)]) > 4000.0);
}

/// Решение игрока: уникальная вещь сначала ищется точно и сама не ослабляется, остальные — в «Быстрой цене».
#[test]
fn uniques_start_exact() {
    let p = Pack::load();
    let it = parse(&p, &astramentis(7, 86)).unwrap();
    let mut pl = plan(&p, &it, 0.1, None);
    assert_eq!((pl.preset, pl.strict(), pl.levels()), (Preset::Exact, true, 1));
    assert_eq!(picked(&pl), [(279.0, Some(279.0), None)]);
    pl.similar = true; // «Показать похожие»
    assert_eq!(pl.levels(), 3);
    pl.range(Preset::Quick);
    assert_eq!((pl.strict(), picked(&pl)), (false, vec![(279.0, Some(263.0), None)]));
    assert_eq!(plan(&p, &parse(&p, SWORD).unwrap(), 0.1, None).preset, Preset::Quick);
}

/// Всё, что продаётся на бирже: игра отдаёт русский текст, программа узнаёт вещь и берёт цену с биржи.
#[test]
fn every_exchange_item_is_recognised() {
    let p = Pack::load();
    let (mut bad, mut unknown) = (vec![], 0);
    for l in include_str!("samples_exchange.txt").lines() {
        let (cat, en) = l.split_once('\t').unwrap();
        let Some(e) = p.item(Ns::Item, en).or_else(|| p.item(Ns::Gem, en)) else {
            unknown += 1; // новые вещи, для которых биржа GGG даёт только служебное имя
            continue;
        };
        for name in [e.ru, e.en] {
            let gem = e.ns == Ns::Gem;
            let text = if gem { format!("Класс предмета: Камни поддержки\nРедкость: Камень\n{name}\n--------\nПоддержка\n") } else { format!("Класс предмета: Валюта\nРедкость: Валюта\n{name}\n--------\nРазмер стопки: 1\u{a0}210/5000\n--------\nОписание\n") };
            match parse(&p, &text) {
                Ok(it) if it.base_en != en => bad.push(format!("{cat} {en}: {name} -> {}", it.base_en)),
                Ok(it) if !gem && it.stack != 1210 => bad.push(format!("{cat} {en}: стопка {}", it.stack)),
                Ok(it) if !crate::eval::on_exchange(&it) => bad.push(format!("{cat} {en}: не биржа, {}", it.category)),
                Ok(_) => {}
                Err(e) => bad.push(format!("{cat} {en}: {e}")),
            }
        }
    }
    assert!(bad.is_empty(), "{} {bad:#?}", bad.len());
    assert!(unknown <= 3, "{unknown}");
    // так игра отдаёт осколок по простому Ctrl+C
    let it = parse(&p, "Класс предмета: Валюта\r\nРедкость: Валюта\r\nОсколок Разлома\r\n--------\r\nРазмер стопки: 10/300\r\n--------\r\nОбъедините 300 осколков, чтобы создать откровенный дар утробы.\r\n").unwrap();
    assert_eq!((it.base_en.as_str(), it.stack), ("Breach Splinter", 10));
}

#[test]
fn exchange_query_uses_available_status() {
    let p = Pack::load();
    let cases = [
        ("Валюта", "Божественная сфера", "Divine Orb"),
        ("Валюта", "Сфера хаоса", "Chaos Orb"),
        ("Валюта", "Предзнаменование света", "Omen of Light"),
        ("Валюта", "Древняя челюсть", "Ancient Jawbone"),
        ("Валюта", "Неогранённый камень умения (уровень 20)", "Uncut Skill Gem (Level 20)"),
        ("Камни поддержки", "Поток Ракиаты", "Rakiata's Flow"),
    ];
    for (cls, ru, en) in cases {
        let is_gem = cls.contains("Камни");
        let text = if is_gem {
            format!("Класс предмета: {cls}\nРедкость: Камень\n{ru}\n--------\nПоддержка\n")
        } else {
            format!("Класс предмета: {cls}\nРедкость: Валюта\n{ru}\n--------\nРазмер стопки: 1/20\n")
        };
        let it = parse(&p, &text).unwrap_or_else(|e| panic!("{en}: {e}"));
        assert!(crate::eval::on_exchange(&it), "{en} must be on_exchange");
        let pl = plan(&p, &it, 0.1, None);
        assert_eq!(pl.query(&it, &Shop { status: "securable", ..Default::default() }, 0)["query"]["status"]["option"], "available", "{en}");
        assert_eq!(pl.query(&it, &Shop { status: "online", ..Default::default() }, 0)["query"]["status"]["option"], "online", "{en}");
        assert_eq!(pl.query(&it, &Shop { status: "any", ..Default::default() }, 0)["query"]["status"]["option"], "any", "{en}");
    }
    let gear = parse(&p, SWORD).unwrap();
    assert!(!crate::eval::on_exchange(&gear));
    assert_eq!(plan(&p, &gear, 0.1, None).query(&gear, &Shop { status: "securable", ..Default::default() }, 0)["query"]["status"]["option"], "securable");
}

/// Просьба игрока: у уникальных отмечены все свойства. Проверка на вещах с trade2 нашла ещё три случая.
#[test]
fn uniques_mark_every_line() {
    let p = Pack::load();
    let item = |name: &str, base: &str, lines: &str| parse(&p, &format!("Item Class: Rings\nRarity: Unique\n{name}\n{base}\n--------\nItem Level: 80\n--------\n{lines}")).unwrap();
    // строка с числами целиком в базе: у похожего шаблона с решётками другой код
    let it = item("Igniferis", "Ruby Ring", "{ Unique Modifier }\nEvery 4 seconds, Recover 4 Life for every 0.5 Life Recovery per second from Regeneration\n");
    let pl = plan(&p, &it, 0.1, None);
    assert!(pl.rows.iter().any(|r| r.on && r.fixed && r.target == Target::Stat(vec!["explicit.stat_2262081212".into()])));
    // имени нет в базе: база, свойства и пометка «уникальная»
    let it = item("Совсем новое кольцо", "Ruby Ring", "{ Unique Modifier }\n+15(10-20) to Strength\n");
    let q = plan(&p, &it, 0.1, None).query(&it, &Shop::default(), 0)["query"].clone();
    assert_eq!((q["type"].as_str(), q["filters"]["type_filters"]["filters"]["rarity"]["option"].as_str()), (Some("Ruby Ring"), Some("unique")));
    // осквернение добавило своё свойство; руну вставит любой, её не отмечаем
    let it = item("Igniferis", "Ruby Ring", "+9% to Fire Resistance (enchant)\n--------\n+12% to Cold Resistance (rune)\n--------\n{ Unique Modifier }\n+15(10-20) to Strength\n--------\nCorrupted\n");
    let pl = plan(&p, &it, 0.1, None);
    let on = |k: Kind| pl.rows.iter().find(|r| r.kind == k).unwrap().on;
    assert_eq!((on(Kind::Enchant), on(Kind::Rune), on(Kind::Explicit)), (true, false, true));
}

/// Основной адрес trade2 закрыт (VPN, обслуживание), а запасной работает: игрок этого не замечает.
#[test]
fn closed_address_is_replaced() {
    struct Closed(u32, bool, Fake);
    impl Http for Closed {
        fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
            let shut = self.1 || h == "www.pathofexile.com";
            let r = self.2.send(m, h, path, body);
            if shut { Ok(Resp { status: self.0, headers: vec![], body: b"<html>".to_vec() }) } else { r }
        }
    }
    let fake = || Fake { log: Default::default(), dead: None, empty: 0 };
    let body = r#"{"query":{}}"#;
    for status in [403, 503] {
        let (mut c, http) = (Client::default(), Closed(status, false, fake()));
        assert_eq!(c.find(&http, "L", body).map(|b| b.total).ok(), Some(141));
        // дальше сразу по рабочему адресу
        assert!(c.find(&http, "L", body).is_ok());
        assert_eq!(http.2.log.borrow().len(), 3);
        // закрыты оба: один заход на каждый и понятная причина
        let (mut c, http) = (Client::default(), Closed(status, true, fake()));
        let e = c.find(&http, "L", body).err().unwrap();
        assert!(e.contains(if status == 403 { "не пускает" } else { "не отвечает" }), "{e}");
        assert_eq!((http.2.log.borrow().len(), c.status), (2, status));
    }
}

#[test]
fn old_rates_and_few_sellers_are_seen() {
    let m = Market::from_site(br#"{"league":"L","latest_epoch":1000000,"items":[{"name":"Divine Orb","price_ex":300}]}"#).unwrap();
    assert!(!m.old(1000000 + 3 * 3600) && m.old(1000000 + 7 * 3600) && !Market::default().old(1000000));
    let list: Vec<_> = (0..20).map(|n| crate::price::Listing { ex: Some(10.0 + n as f32), seller: ["a", "b"][n % 2].into(), ..Default::default() }).collect();
    let e = estimate(&list, 20, 0).unwrap();
    assert_eq!((e.sellers, e.few), (2, true));
}

/// Руну вставит любой: собственные числа уникальной вещи ищутся без неё.
#[test]
fn rune_stays_out_of_unique_totals() {
    let pack = Pack::load();
    let item = |lines: &str| parse(&pack, &format!("Item Class: Boots\nRarity: Unique\nThunderstep\nSteeltoe Boots\n--------\nItem Level: 81\n--------\n{lines}")).unwrap();
    let stats = |lines: &str| {
        let it = item(lines);
        let p = plan(&pack, &it, 0.1, None);
        p.query(&it, &Shop::default(), 0)["query"]["stats"][0]["filters"].clone()
    };
    let one = "{ Unique Modifier }\n+38(30-50)% to Lightning Resistance\n";
    let rune = "+12% to Cold Resistance (rune)\n--------\n";
    assert_eq!(stats(&format!("{rune}{one}")), serde_json::json!([{"id": "explicit.stat_1671376347", "value": {"min": 38}}]));
    // две своих строки складываются как раньше, руна к ним не добавляется
    let two = format!("{one}{{ Unique Modifier }}\n+20(10-30)% to Fire Resistance\n");
    let sum = serde_json::json!([{"id": "pseudo.pseudo_total_elemental_resistance", "value": {"min": 58}}]);
    assert_eq!((stats(&two), stats(&format!("{rune}{two}"))), (sum.clone(), sum));
    let strong = "+15 to Strength (rune)\n--------\n{ Unique Modifier }\n+20(10-30) to Strength\n";
    assert_eq!(stats(strong)[0]["value"]["min"], 20);
}

/// Осквернённая вещь ищется среди всех, обычная только среди тех, которые можно изменить (решение пользователя).
#[test]
fn corrupted_searches_among_all() {
    let pack = Pack::load();
    let ring = "Item Class: Rings\nRarity: Rare\nDoom Loop\nSapphire Ring\n--------\nItem Level: 81\n--------\n{ Prefix Modifier \"Virile\" (Tier: 1) }\n+119(100-119) to maximum Life\n";
    for (text, want) in [(ring.to_string(), serde_json::json!("false")), (format!("{ring}--------\nCorrupted\n"), serde_json::Value::Null)] {
        let it = parse(&pack, &text).unwrap();
        let p = plan(&pack, &it, 0.1, None);
        assert!((0..3).all(|l| p.query(&it, &Shop::default(), l)["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"] == want));
    }
}

/// Цена личного обмена не попадает в общую базу.
#[test]
fn in_person_price_is_not_shared() {
    let pack = Pack::load();
    let it = parse(&pack, "Item Class: Rings\nRarity: Unique\nIgniferis\nRuby Ring\n--------\nItem Level: 80\n").unwrap();
    let p = plan(&pack, &it, 0.1, None);
    let lot = |n: u32| crate::price::Listing { ex: Some(n as f32), amount: n as f32, currency: "exalted".into(), seller: n.to_string(), ..Default::default() };
    let mut f = crate::trade::Found::default();
    (f.total, f.list) = (6, (1..7).map(lot).collect());
    assert!(crate::uniq::sight(&p, &it, &Shop::default(), &f, None).is_some());
    assert!(crate::uniq::sight(&p, &it, &Shop { status: "online", ..Default::default() }, &f, None).is_none());
}

#[test]
fn settings_survive_any_notepad() {
    use crate::settings::{decode, Channel, Config};
    let mine = Config { hotkey: "Ctrl+D".into(), slack: 12.5, share: false, league: "Standard".into(), channel: Channel::Beta, ..Default::default() };
    let text = mine.text();
    assert!(text.contains("channel = beta"));
    assert_eq!(Config::parse(&decode(text.as_bytes())), mine);
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(Config::parse(&decode(&wide)), mine);
    // Блокнот в кодировке ANSI: русские буквы одним байтом
    let ansi: Vec<u8> = text.chars().filter_map(|c| match c as u32 { n @ 0..=127 => Some(n as u8), n @ 0x410..=0x44F => Some((n - 0x410 + 0xC0) as u8), _ => None }).collect();
    assert_eq!(Config::parse(&decode(&ansi)), mine);
    for (raw, want) in [("channel = beta", Channel::Beta), ("channel = Modded", Channel::Beta), ("channel = бета", Channel::Beta), ("channel = stable", Channel::Stable), ("channel = ???", Channel::Stable), ("", Channel::Stable)] {
        assert_eq!(Config::parse(raw).channel, want, "{raw}");
    }
    // прежняя строка про личный обмен больше ничего не значит, запятая в числе подходит, канал по умолчанию — Stable
    assert_eq!(Config::parse("instant = нет\nslack = 12,5\nscale = 1,2\n"), Config { slack: 12.5, scale: 1.2, channel: Channel::Stable, ..Default::default() });
}

#[test]
fn display_scaling_auto_adaptation_and_settings_roundtrip() {
    use crate::settings::{auto_base_scale, effective_dpi, effective_scale, Config, DisplayCfg};

    // 1. Автоадаптация: база 1080p, без двойного умножения с системным DPI Windows
    let approx = |a: f32, b: f32| (a - b).abs() < 0.005;
    // FullHD 1080p при 100% DPI -> 1.0 (как раньше)
    assert!(approx(auto_base_scale(96, 1080, true), 1.0));
    // FullHD 1080p при 125% DPI (ноутбук) -> уважает DPI Windows 1.25
    assert!(approx(auto_base_scale(120, 1080, true), 1.25));
    // 2K 1440p при 100% DPI -> автоадаптация 1440/1080 ≈ 1.333
    assert!(approx(auto_base_scale(96, 1440, true), 1440.0 / 1080.0));
    // 2K 1440p при 125% DPI -> не двоит (1.25*1.333=1.67), берёт max = 1.333
    assert!(approx(auto_base_scale(120, 1440, true), 1440.0 / 1080.0));
    // 2K 1440p при 150% DPI -> уважает более высокий DPI Windows = 1.50
    assert!(approx(auto_base_scale(144, 1440, true), 1.50));
    // 4K 2160p при 100% и 150% DPI -> 2.0 без удвоения
    assert!(approx(auto_base_scale(96, 2160, true), 2.0));
    assert!(approx(auto_base_scale(144, 2160, true), 2.0));
    // Маленький экран 900p при 100% DPI -> слегка компактнее (0.833), 720p -> не мельче 0.80
    assert!(approx(auto_base_scale(96, 900, true), 900.0 / 1080.0));
    assert!(approx(auto_base_scale(96, 720, true), 0.80));
    // С выключенной автоадаптацией -> строго системный DPI Windows
    assert!(approx(auto_base_scale(96, 1440, false), 1.0));
    assert!(approx(auto_base_scale(120, 1440, false), 1.25));

    // Итоговый масштаб и DPI: автобаза × ручной множитель
    assert!(approx(effective_scale(96, 1440, true, 1.15), (1440.0 / 1080.0) * 1.15));
    assert!(approx(effective_dpi(96, 1440, true, 1.0), 96.0 * (1440.0 / 1080.0)));
    // Защита от экстремальных перекосов
    assert!(approx(effective_scale(192, 2160, true, 2.0), 3.0));

    // 2. Разбор и запись settings.ini: проценты, запятые, граничные значения и совместимость со старым ini
    let raw = "\
        auto_scale = нет\n\
        scale = 125%\n\
        font_scale = 1,25\n\
        panel_width = 115 %\n\
        menu_scale = 0,95\n\
        marks_scale = 140%\n";
    let parsed = Config::parse(raw);
    let d = parsed.display();
    assert_eq!(
        d,
        DisplayCfg {
            auto_scale: false,
            scale: 1.25,
            font_scale: 1.25,
            panel_width: 1.15,
            menu_scale: 0.95,
            marks_scale: 1.40,
        }
    );
    assert!(!d.is_default());
    assert!(DisplayCfg::default().is_default());

    let text = parsed.text();
    assert!(text.contains("auto_scale = нет"));
    assert!(text.contains("scale = 1.25"));
    assert!(text.contains("font_scale = 1.25"));
    assert!(text.contains("panel_width = 1.15"));
    assert!(text.contains("menu_scale = 0.95"));
    assert!(text.contains("marks_scale = 1.4"));
    assert_eq!(Config::parse(&text), parsed);

    // Ограничение диапазонов (clamp)
    let clamped = Config::parse("scale = 99\nfont_scale = 0.1\npanel_width = 500%\nmenu_scale = 0.1\nmarks_scale = 9\n");
    assert_eq!(clamped.scale, 2.0);
    assert_eq!(clamped.font_scale, 0.8);
    assert_eq!(clamped.panel_width, 1.5);
    assert_eq!(clamped.menu_scale, 0.7);
    assert_eq!(clamped.marks_scale, 2.0);

    // Совместимость со Stable settings.ini без новых ключей: все новые поля берут значения по умолчанию
    let legacy = Config::parse("hotkey = Alt+E\nscale = 1.1\n");
    assert!(legacy.auto_scale);
    assert_eq!(legacy.scale, 1.1);
    assert_eq!(legacy.font_scale, 1.0);
    assert_eq!(legacy.panel_width, 1.0);
    assert_eq!(legacy.menu_scale, 1.0);
    assert_eq!(legacy.marks_scale, 1.0);
}

#[test]
fn odd_uniques_use_their_own_stat() {
    let pack = Pack::load();
    for (name, base, line, id) in [
        ("Quecholli", "Crumbling Maul", "+14(10-15) to all Attributes", "explicit.stat_1379411836"),
        ("The Flesh Poppet", "Vicious Talisman", "+12(7-13) to all Attributes", "explicit.stat_1379411836"),
        ("Dusk Vigil", "Ashen Staff", "52(52-59)% more Spell Damage", "explicit.stat_586295982"),
        ("The Celestial Brace", "Destroyer Mitts", "20(15-25)% increased Block chance", "explicit.stat_4147897060"),
    ] {
        let text = format!("Item Class: X\nRarity: Unique\n{name}\n{base}\n--------\nItem Level: 80\n--------\n{{ Unique Modifier }}\n{line}\n");
        let it = parse(&pack, &text).unwrap();
        let f = it.lines.iter().find_map(|l| l.found.as_ref()).unwrap();
        assert_eq!(pack.stat_at(f.off).id("explicit"), Some(id), "{name}");
    }
}

/// Вещь со снимка пользователя: умение 18 уровня, постоянные числа и строка без чисел ищутся сразу.
#[test]
fn unique_skill_level_is_searched() {
    let pack = Pack::load();
    let text = "Item Class: Sceptres\nRarity: Unique\nPalm of the Dreamer\nShrine Sceptre\n--------\nItem Level: 83\n--------\nGrants Skill: Level 18 Impurity\n--------\n\
{ Unique Modifier }\n100% reduced Spirit\n{ Unique Modifier }\nGain 27% of Damage as Extra Chaos Damage\n\
{ Unique Modifier }\nAllies in your Presence deal 15(13-17) to 30(25-37) added Attack Chaos Damage\n\
{ Unique Modifier }\n+11(7-13) to all Attributes\n{ Unique Modifier }\n23% reduced Light Radius\n\
{ Unique Modifier }\n7(-13-13)% increased Skill Effect Duration\n{ Unique Modifier }\nGrants effect of Dreaming Gloom Shrine\n--------\nCorrupted\n";
    let it = parse(&pack, text).unwrap();
    let mut p = plan(&pack, &it, 0.1, None);
    for (preset, level) in [(Preset::Exact, 18), (Preset::Quick, 17), (Preset::Wide, 16)] {
        p.range(preset);
        let q = p.query(&it, &Shop::default(), 0);
        let f = q["query"]["stats"][0]["filters"].as_array().unwrap().clone();
        assert_eq!(f.len(), 8, "{f:#?}");
        assert!(f.contains(&serde_json::json!({"id": "skill.impurity", "value": {"min": level}})), "{f:#?}");
        assert!(f.iter().any(|x| x["id"] == "explicit.stat_1379411836"), "{f:#?}");
    }
}

#[test]
fn field_keeps_number() {
    use crate::field::{Edit, Key};
    let press = |e: &mut Edit, keys: &[Key]| keys.iter().for_each(|k| e.press(*k, false));
    // щёлкнули и ушли: число на месте, ничего не изменилось, даже если на экране оно округлено
    let e = Edit::new(3, false, Some(22.54));
    assert_eq!((e.text.as_str(), e.caret, e.result()), ("22.5", 4, None));
    // 22.5 -> 25 -> 125
    let mut e = e;
    press(&mut e, &[Key::Left, Key::Back, Key::Left, Key::Delete]);
    assert_eq!((e.text.as_str(), e.result()), ("25", Some(Some(25.0))));
    press(&mut e, &[Key::Home, Key::Char('1')]);
    assert_eq!((e.text.as_str(), e.caret, e.result()), ("125", 1, Some(Some(125.0))));
    // минус меняет знак, цифра перед ним не встаёт, вторая точка не нужна
    let mut e = Edit::new(0, true, Some(-23.0));
    press(&mut e, &[Key::Home, Key::Char('1')]);
    assert_eq!(e.text, "-123");
    press(&mut e, &[Key::Char('-'), Key::End, Key::Char('.'), Key::Char('.'), Key::Char('5')]);
    assert_eq!((e.text.as_str(), e.result()), ("123.5", Some(Some(123.5))));
    // стёрли всё: границы нет; пустое поле, которое не трогали, ничего не меняет
    let mut e = Edit::new(0, false, Some(7.0));
    press(&mut e, &[Key::Back, Key::Back]);
    assert_eq!(e.result(), Some(None));
    assert_eq!(Edit::new(0, true, None).result(), None);
    // щелчок ставит курсор к ближайшему краю цифры
    let mut e = Edit::new(0, false, Some(100.0));
    for (x, at) in [(-5.0, 0), (6.0, 1), (11.0, 2), (90.0, 3)] {
        e.point(x, false, |s| s.len() as f32 * 6.0);
        assert_eq!(e.caret, at);
    }
}

/// Граница стоит с той стороны, где числа лучше: пояс с 14% уменьшения зарядов не должен искать пояса с 5%.
#[test]
fn reduced_numbers_look_for_better() {
    let pack = Pack::load();
    for (line, id, min, max) in [
        ("14% reduced Charm Charges used", "1570770415", Some(14.0), None),
        ("5% increased Charm Charges used", "1570770415", Some(-5.0), None),
        ("14% reduced Flask Charges used", "644456512", Some(14.0), None),
        ("40% reduced Effect of Chill on you", "1478653032", Some(40.0), None),
        ("40% reduced effect of Shock on you", "3801067695", Some(40.0), None),
        ("40% reduced Magnitude of Ignite on you", "1269971728", Some(40.0), None),
        ("40% reduced Poison Duration on you", "3301100256", None, Some(-40.0)),
        ("40% reduced Duration of Bleeding on You", "1692879867", None, Some(-40.0)),
        ("15% reduced Charges per use", "388617051", None, Some(-15.0)),
    ] {
        let text = format!("Item Class: Belts\nRarity: Rare\nDoom Girdle\nWide Belt\n--------\nItem Level: 80\n--------\n{{ Suffix Modifier \"X\" (Tier: 1) }}\n{line}\n");
        let it = parse(&pack, &text).unwrap();
        let mut p = plan(&pack, &it, 0.1, None);
        p.range(Preset::Exact);
        let r = p.rows.iter().find(|r| matches!(&r.target, Target::Stat(i) if i[0].ends_with(id))).expect(line);
        assert_eq!((r.min, r.max), (min, max), "{line}");
    }
}

/// Путевой камень ищется точно по итогам из шапки: 29/7/41/44 стоит в сотни раз дороже любого камня того же уровня.
#[test]
fn waystone_totals() {
    let p = Pack::load();
    let ru = "Класс предмета: Путевые камни\nРедкость: Редкий\nНечестивая экспедиция\nПутевой камень (Ур. 15)\n--------\nУровень монстров: 79\nДоступно возрождений: 0 (augmented)\nРедкость предметов: +29% (augmented)\nРазмер групп монстров: +7% (augmented)\nРедкость монстров: +41% (augmented)\nЭффективность монстров: +44% (augmented)\nШанс выпадения путевого камня: +110% (augmented)\n--------\nУровень предмета: 82\n--------\n{ Префикс \"Tough\" (Уровень: 1) }\nНа 20(20-25)% больше здоровья монстров\n--------\nОсквернено";
    let en = "Item Class: Waystones\nRarity: Rare\nUnholy Expedition\nWaystone (Tier 15)\n--------\nMonster Level: 79\nRevives Available: 0 (augmented)\nItem Rarity: +29% (augmented)\nPack Size: +7% (augmented)\nMonster Rarity: +41% (augmented)\nMonster Effectiveness: +44% (augmented)\nWaystone Drop Chance: +110% (augmented)\n--------\nItem Level: 82\n--------\nCorrupted";
    for text in [ru, en] {
        let it = parse(&p, text).unwrap();
        let mut pl = plan(&p, &it, 0.1, None);
        assert_eq!((pl.preset, pl.strict(), pl.levels()), (Preset::Exact, true, 1));
        let q = pl.query(&it, &Shop::default(), 0);
        assert_eq!(q["query"]["type"], "Waystone (Tier 15)");
        let want = serde_json::json!({"map_iir": {"min": 29}, "map_packsize": {"min": 7}, "map_rare_monsters": {"min": 41}, "map_magic_monsters": {"min": 44}, "map_bonus": {"min": 110}});
        assert_eq!(q["query"]["filters"]["map_filters"]["filters"], want);
        assert!(q["query"]["stats"][0]["filters"].as_array().unwrap().is_empty());
        pl.range(Preset::Wide);
        assert_eq!(pl.query(&it, &Shop::default(), 0)["query"]["filters"]["map_filters"]["filters"]["map_rare_monsters"]["min"], 36);
    }
}

/// Осквернение меняет и постоянные числа, поэтому у осквернённой вещи расширяются все, а у обычной только разброс и уровень умения.
#[test]
fn corrupted_unique_widens_every_number() {
    let pack = Pack::load();
    let text = "Item Class: Sceptres\nRarity: Unique\nGuiding Palm of the Eye\nShrine Sceptre\n--------\nItem Level: 79\n--------\nGrants Skill: Level 17 Purity of Ice\n--------\n\
{ Unique Modifier }\n58% reduced Spirit\n{ Unique Modifier }\nGain 28% of Damage as Extra Cold Damage\n\
{ Unique Modifier }\nAllies in your Presence deal 15(15-23) to 26(28-35) added Attack Cold Damage\n\
{ Unique Modifier }\n61% of your Base Life Regeneration is granted to Allies in your Presence\n\
{ Unique Modifier }\n+29(20-30) to Intelligence\n{ Unique Modifier }\n29% increased Light Radius\n\
{ Unique Modifier }\nGrants effect of Guided Freezing Shrine\n";
    let mins = |text: &str, preset| {
        let it = parse(&pack, text).unwrap();
        let mut p = plan(&pack, &it, 0.1, None);
        p.range(preset);
        p.rows.iter().filter(|r| r.own).filter_map(|r| r.min).collect::<Vec<_>>()
    };
    let bad = format!("{text}--------\nCorrupted\n");
    let own = [17.0, -58.0, 28.0, 20.5, 61.0, 29.0, 29.0];
    assert_eq!(mins(&bad, Preset::Exact), own);
    assert_eq!(mins(&bad, Preset::Quick), [16.0, -61.0, 26.0, 20.0, 57.0, 28.0, 27.0]);
    assert_eq!(mins(&bad, Preset::Wide), [15.0, -64.0, 25.0, 19.0, 54.0, 27.0, 26.0]);
    assert_eq!(mins(text, Preset::Exact), own);
    assert_eq!(mins(text, Preset::Wide), [15.0, -58.0, 28.0, 20.5, 61.0, 27.0, 29.0]);
}

/// Минус из буфера ставит знак, а не переключает его.
#[test]
fn pasted_minus_stays_minus() {
    use crate::field::Edit;
    let mut e = Edit::new(0, false, Some(-12.0));
    e.all();
    e.paste("-5");
    assert_eq!(e.text, "-5");
    e.paste("-5");
    assert_eq!(e.text, "-55");
    let mut e = Edit::new(0, false, None);
    e.paste(" -7,5 ");
    assert_eq!(e.result(), Some(Some(-7.5)));
}

#[test]
fn field_selects_like_windows() {
    use crate::field::{Edit, Key};
    let new = |v| Edit::new(0, false, Some(v));
    // двойной щелчок или Ctrl+A, и новые цифры вместо старых
    let mut e = new(181.0);
    e.press(Key::All, false);
    assert_eq!(e.picked(), 0..3);
    "25".chars().for_each(|c| e.press(Key::Char(c), false));
    assert_eq!((e.text.as_str(), e.caret, e.picked().is_empty()), ("25", 2, true));
    // Shift со стрелкой и с Home, замена куска
    let mut e = new(181.0);
    e.press(Key::Left, true);
    e.press(Key::Left, true);
    e.press(Key::Char('5'), false);
    assert_eq!(e.text, "15");
    e.press(Key::Home, true);
    e.press(Key::Back, false);
    assert_eq!((e.text.as_str(), e.result()), ("", Some(None)));
    // стрелка без Shift снимает выделение у края
    let mut e = new(181.0);
    e.press(Key::All, false);
    e.press(Key::Left, false);
    assert_eq!((e.caret, e.picked()), (0, 0..0));
    // мышью: нажали слева, протянули вправо и обратно
    let w = |s: &str| s.len() as f32 * 6.0;
    e.point(6.0, false, w);
    e.point(90.0, true, w);
    assert_eq!(e.picked(), 1..3);
    e.point(-9.0, true, w);
    assert_eq!(e.picked(), 0..1);
    // выделенное вместе с минусом и с точкой тоже заменяется
    let mut e = new(-22.5);
    e.press(Key::All, false);
    e.press(Key::Char('.'), false);
    e.press(Key::Char('7'), false);
    assert_eq!(e.result(), Some(Some(0.7)));
    let mut e = new(23.0);
    e.press(Key::All, false);
    e.press(Key::Char('-'), false);
    e.press(Key::Char('4'), false);
    assert_eq!(e.text, "-4");
    // полное поле: выделенное заменить можно, лишнюю точку нельзя, и выделение цело
    let mut e = new(22.5);
    e.press(Key::Home, false);
    e.press(Key::Right, true);
    e.press(Key::Char('.'), false);
    assert_eq!((e.text.as_str(), e.picked()), ("22.5", 0..1));
    // вставка только числом
    e.press(Key::All, false);
    e.paste("меч");
    assert_eq!(e.text, "22.5");
    e.paste(" 17,5\r\n");
    assert_eq!(e.text, "17.5");
}

#[test]
fn window_stays_where_it_was_put() {
    use crate::stay::*;
    let game = (0, 0, 2560, 1440);
    // узкое окно у инвентаря растёт влево, вещи остаются открытыми
    let p = Place::usual(game, 2000);
    let edge = 2560 - side(game);
    assert_eq!((p.at(game, 428).0 + 428, p.at(game, 570).0 + 570), (edge, edge));
    let p = Place::usual(game, 300);
    assert_eq!((p.at(game, 428).0, p.at(game, 570).0), (side(game), side(game)));
    // перетащили, перезапустили — место то же
    let p = Place::moved(game, (1900, 200), 570);
    assert!(p.right);
    assert_eq!(Place::load(&p.save()), Some(p));
    assert_eq!(p.at(game, 570), (1900, 200));
    // игра в окне сдвинулась — окно цены вместе с ней
    assert_eq!(p.at((100, 50, 2560, 1440), 570), (2000, 250));
    for bad in ["", "left", "left 5", "up 1 2", "left a b", "right 999999999999 0", "left 2000000 0"] {
        assert_eq!(Place::load(bad), None, "{bad}");
    }
    // экран стал меньше или второй монитор отключили
    let small = (0, 0, 1920, 1080);
    let far = Place { right: false, x: 3000, y: 1300 };
    assert_eq!(fit(far.at(small, 570), (570, 900), small), (1350, 180));
    assert_eq!(fit((-900, -50), (570, 900), small), (0, 0));
    assert_eq!(fit((40, 40), (2000, 1200), small), (0, 0));
    assert_eq!(fit((700, 60), (570, 900), small), (700, 60));
}

#[test]
fn trade_limit_reset_unblocks_immediately() {
    let t = Instant::now();
    let mut l = Limiter::new(&[(2, 10)]);
    l.hit(t);
    l.hit(t);
    l.learn(&Resp { status: 429, headers: vec![("Retry-After".into(), "120".into())], body: vec![] }, t);
    assert!(l.wait(t).as_secs() == 120 && l.is_blocked(t));
    l.reset();
    assert_eq!(l.wait(t), Duration::ZERO);
    assert!(!l.is_blocked(t) && l.can_fit(2, t));

    // Desk после 429 держит блокировку, но ручной сброс снимает её сразу вместе с счётчиками.
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    struct Gate(std::cell::Cell<bool>, Fake);
    impl Http for Gate {
        fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
            if self.0.get() {
                Ok(Resp { status: 429, headers: vec![("Retry-After".into(), "180".into())], body: vec![] })
            } else {
                self.1.send(m, h, path, body)
            }
        }
    }
    let http = Gate(std::cell::Cell::new(true), Fake::new(0));
    let mut desk = Desk::default();
    assert!(matches!(desk.search(&http, "L", &pl, &it, &Shop::default(), How::Auto), Err(Trouble::Limit(_))));
    assert!(desk.held());
    http.0.set(false);
    // без сброса даже кнопка не пройдёт раньше срока
    assert!(matches!(desk.search(&http, "L", &pl, &it, &Shop::default(), How::Fresh), Err(Trouble::Limit(_))));
    // после сброса поиск идёт сразу, в том числе автоматически
    desk.reset_limit();
    assert!(!desk.held() && desk.next(Instant::now()).is_zero());
    let f = desk.search(&http, "L", &pl, &it, &Shop::default(), How::Auto).unwrap();
    assert_eq!(f.list.len(), 20);
}

/// Предфильтр книги экспедиции: узнаёт светлый пергамент и мгновенно отсекает тёмные экраны/тайник без WinRT OCR.
#[test]
fn looks_like_book_distinguishes_parchment_from_dark_ui() {
    let to_bgra = |rgba: &[u8]| -> Vec<u8> {
        rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
    };
    let book = crate::png::decode(include_bytes!("shots/book_one_row.png")).unwrap();
    assert!(scan::looks_like_book(&to_bgra(&book.px), book.w as usize, book.h as usize));
    for raw in [include_bytes!("shots/full_hd.png").as_slice(), include_bytes!("shots/plates.png").as_slice()] {
        let dark = crate::png::decode(raw).unwrap();
        assert!(!scan::looks_like_book(&to_bgra(&dark.px), dark.w as usize, dark.h as usize));
    }
    let black = vec![20u8; 400 * 600 * 4];
    assert!(!scan::looks_like_book(&black, 400, 600));
}

/// В книге одна награда (24.12.2026, снимок игрока): целиком Windows такую страницу не читает, а вырезанную строку читает.
#[test]
fn book_with_one_row() {
    let i = crate::png::decode(include_bytes!("shots/book_one_row.png")).unwrap();
    let g = scan::prepare(&i.px, i.w as usize, i.h as usize, 2600);
    let (p, m) = (Pack::load(), rates());
    let read = |g: &scan::Gray| {
        assert!((400..500).contains(&g.h) && g.w == 720, "{}x{}", g.w, g.h);
        // так ответила настоящая Windows
        ["туна погони Фаррул (1)", "Руна погони Фаррул (1)", "Руна погони Фаррул (1)"].iter().enumerate().map(|(n, s)| line(s, 490.0, 95.0 + n as f32 * (g.h / 3) as f32)).collect()
    };
    let f = scan::page(&Names::new(&p, &m), &m, &g, 0.96..1.01, &[line("Фог", 300.0, 500.0)], |g| if g.h > 200 { read(g) } else { vec![] }, |_| ());
    assert_eq!(f.iter().map(|f| (f.en.as_str(), f.count)).collect::<Vec<_>>(), [("Farrul's Rune of the Chase", 1)]);
    assert!((200.0..280.0).contains(&f[0].y), "{}", f[0].y);
}

/// Дополнение базы (tools/base_extra.json): каждая вещь находится по обоим именам и коду, каждое свойство по всем словам.
#[test]
fn extra_base_is_complete() {
    let p = Pack::load();
    let extra: serde_json::Value = serde_json::from_str(include_str!("../tools/base_extra.json")).unwrap();
    let list = |k: &str| extra[k].as_array().unwrap().clone();
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").replace('\n', " ");
    for i in list("items") {
        let (en, ru, tag) = (s(&i, "en"), s(&i, "ru"), s(&i, "tag"));
        for n in [&en, &ru] {
            let e = p.item(Ns::Item, n).or(p.item(Ns::Gem, n)).unwrap_or_else(|| panic!("{n}"));
            assert_eq!((e.en, e.ru), (en.as_str(), ru.as_str()));
        }
        assert!(tag.is_empty() || p.item(Ns::Item, &format!("tag:{tag}")).is_some_and(|e| e.en == en && e.tag == tag), "{en}");
    }
    for x in list("stats") {
        let also = x["also"].as_array().cloned().unwrap_or_default();
        for t in [s(&x, "en"), s(&x, "ru")].into_iter().chain(also.iter().map(|a| s(a, "text"))) {
            assert!(p.stats(&crate::pack::norm(&t)).any(|m| m.stat.ids == s(&x, "ids")), "{t}");
        }
    }
    for x in list("phrases") {
        let (a, b): (Vec<_>, Vec<_>) = (p.stats(&crate::pack::norm(&s(&x, "text"))).collect(), p.stats(&crate::pack::norm(&s(&x, "as"))).collect());
        assert!(!a.is_empty() && a.iter().all(|m| b.iter().any(|n| m.off == n.off)), "{}", s(&x, "text"));
    }
    for (k, v) in extra["meta"].as_object().unwrap() {
        let name = v.as_str().unwrap();
        assert_eq!(p.meta_name(k), Some(name), "meta {k}");
    }
    // прежнее имя товара и прежний код биржи по-прежнему ведут к нему
    assert_eq!(p.item(Ns::Item, "Алая медь").unwrap().tag, "sanguar-resin");
    assert_eq!(p.item(Ns::Item, "tag:crimson-copper").unwrap().en, "Sanguar Resin");
}

/// Рунический барьер на вещи: строка с числом как у trade2 (качество 20%). Отмечена, только если барьер усилен свойством,
/// как и «Шанс блока», а свойства про барьер не теряются.
#[test]
fn runic_ward_is_a_row() {
    let p = Pack::load();
    let text = |label: &str, line: &str, name: &str| format!("Класс предмета: Нательные доспехи\nРедкость: Редкий\nDragon Coat\n{name}\n--------\nБроня: 195\nУклонение: 176\n{label}: 85\n--------\nУровень предмета: 80\n--------\n{line}\n");
    for (label, line, on) in [
        ("Рунический барьер", "24% увеличение рунического барьера", true),
        ("Runic Ward", "24% increased Runic Ward", true),
        ("Рунический барьер", "+24 к максимуму здоровья", false),
    ] {
        let it = parse(&p, &text(label, line, "Рунномастерское одеяние аскета")).unwrap();
        assert_eq!((it.ward, it.base_en.as_str(), it.lines.len()), (85.0, "Runemastered Ascetic Garb", 1));
        assert!(it.lines[0].found.is_some());
        let mut pl = plan(&p, &it, 0.0, None);
        let r = pl.rows.iter_mut().find(|r| r.target == Target::Num("equipment_filters", "ward")).unwrap();
        assert_eq!((r.val.as_str(), r.on), ("102", on));
        r.on = true;
        assert!(pl.query(&it, &Shop::default(), 0).to_string().contains(r#""ward":{"min":1"#));
    }
    // строка свойства, которая начинается с названия барьера, это не число барьера
    let it = parse(&p, &text("Броня", "Рунический барьер не восстанавливается", "Наряд аскета")).unwrap();
    assert_eq!((it.ward, it.lines.len()), (0.0, 0));
}

/// Подсчёт занятых слотов аффиксов по `{ ... }`-заголовкам: гибриды, дублирующиеся статы, расколотые/очернённые/ремесленные,
/// нераскрытый `Veiled`, незнакомые моды нового патча и `None` при обычном `Ctrl+C`.
#[test]
fn affix_counts_handle_hybrids_fractured_desecrated_and_veiled() {
    let p = Pack::load();
    let by_name = |src: &'static str, name: &str| parse(&p, samples(src).into_iter().find(|(n, _)| *n == name).unwrap().1).unwrap();

    // Гибрид Dictator's + десекрация + раскол: ровно 3P / 3S, открытых нет
    let xbow = by_name(EN, "HighDamageRareItem");
    assert_eq!((xbow.prefixes, xbow.suffixes), (Some(3), Some(3)));
    let pl = plan(&p, &xbow, 0.1, None);
    assert_eq!(pl.slots.map(|s| (s.open_p(), s.open_s())), Some((0, 0)));
    assert!(!pl.rows.iter().any(|r| r.sect == Sect::Slots));

    // Гибрид Hardened, склеивающийся с Impenetrable: ровно 3P / 3S
    let chest = by_name(EN, "ArmourHighValueRareItem");
    assert_eq!((chest.prefixes, chest.suffixes), (Some(3), Some(3)));

    // Кольцо с имплиситом и гибридом of Warmth: 1P / 3S -> 2 открытых префикса, 0 суффиксов
    let ring = by_name(EN, "RareWithImplicit");
    assert_eq!((ring.prefixes, ring.suffixes), (Some(1), Some(3)));
    let pl = plan(&p, &ring, 0.1, None);
    assert_eq!(pl.slots.map(|s| (s.open_p(), s.open_s())), Some((2, 0)));

    // Жезл с Grants Skill и гибридом of the Hearth: 2P / 2S -> 1 открытый префикс и 1 суффикс
    let wand = by_name(EN, "WandRareItem");
    assert_eq!((wand.prefixes, wand.suffixes), (Some(2), Some(2)));
    let pl = plan(&p, &wand, 0.1, None);
    assert_eq!(pl.slots.map(|s| (s.open_p(), s.open_s())), Some((1, 1)));

    // Нераскрытый очернённый префикс + незнакомый мод будущего патча оба занимают слот
    let mixed = "\
Item Class: Amulets
Rarity: Rare
Fate Torc
Gold Amulet
--------
Item Level: 82
--------
{ Implicit Modifier }
18(12-20)% increased Rarity of Items found
--------
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
{ Prefix Modifier \"Fecund\" (Tier: 1) — Life }
+110(100-119) to maximum Life
{ Suffix Modifier \"of the Future\" (Tier: 1) }
Adds 999 Quantum Frogs
{ Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) — Elemental, Fire, Chaos, Resistance }
+17(13-17)% to Fire and Chaos Resistances";
    let it = parse(&p, mixed).unwrap();
    assert_eq!(it.unrevealed, 1);
    assert_eq!((it.prefixes, it.suffixes), (Some(2), Some(2)));
    let pl = plan(&p, &it, 0.1, None);
    assert_eq!(pl.slots.map(|s| (s.open_p(), s.open_s())), Some((1, 1)));

    // Обычное Ctrl+C без `{ ... }`: слоты неизвестны, пилюли не показываются
    let plain: String = mixed.lines().filter(|l| !l.starts_with('{')).map(|l| format!("{l}\n")).collect();
    let it = parse(&p, &plain).unwrap();
    assert!(!it.detailed && it.prefixes.is_none() && it.suffixes.is_none());
    let pl = plan(&p, &it, 0.1, None);
    assert!(pl.slots.is_none() && !pl.rows.iter().any(|r| r.sect == Sect::Slots));

    // На всех эталонах EN и RU подсчёт занятых слотов совпадает
    for ((n_en, t_en), (n_ru, t_ru)) in samples(EN).into_iter().zip(samples(RU)) {
        assert_eq!(n_en, n_ru);
        let (a, b) = (parse(&p, t_en).unwrap(), parse(&p, t_ru).unwrap());
        assert_eq!((a.prefixes, a.suffixes), (b.prefixes, b.suffixes), "{n_en}");
    }
}

/// Лимиты слотов по классам и базам: 3/3, 2/2 (самоцветы и плитки), 1/1 (синие), 4/2 на Dusk Ring (EN и RU),
/// исключение неизменяемых/уников/карт и защита `open_total` на `sword.txt`.
#[test]
fn open_slots_respect_category_caps_and_dusk_ring() {
    let p = Pack::load();

    // Реальный Dusk Ring (EN): +1 Prefix / -1 Suffix Modifier allowed -> 4P / 2S
    let dusk_en = "\
Item Class: Rings
Rarity: Rare
Gloom Band
Dusk Ring
--------
Requires: Level 64
--------
Item Level: 82
--------
{ Implicit Modifier }
+1 Prefix Modifier allowed
{ Implicit Modifier }
-1 Suffix Modifier allowed
--------
{ Prefix Modifier \"Fecund\" (Tier: 1) — Life }
+115(100-119) to maximum Life
{ Prefix Modifier \"Glinting\" (Tier: 1) — Damage, Physical, Attack }
Adds 14(12-16) to 26(23-29) Physical Damage to Attacks
{ Prefix Modifier \"Flaming\" (Tier: 2) — Damage, Elemental, Fire, Attack }
Adds 18(15-20) to 32(28-36) Fire damage to Attacks
{ Suffix Modifier \"of the Rainbow\" (Tier: 1) — Elemental, Resistance }
+14(13-15)% to all Elemental Resistances";
    let it = parse(&p, dusk_en).unwrap();
    // Явно проверяем, что `-1` сохранился со знаком в `f.value`
    let minus = it.lines.iter().find(|l| l.text.contains("Suffix Modifier allowed")).and_then(|l| l.found.as_ref()).unwrap();
    assert_eq!(minus.value, Some(-1.0));
    let plus = it.lines.iter().find(|l| l.text.contains("Prefix Modifier allowed")).and_then(|l| l.found.as_ref()).unwrap();
    assert_eq!(plus.value, Some(1.0));
    assert_eq!((it.prefixes, it.suffixes), (Some(3), Some(1)));
    let pl = plan(&p, &it, 0.1, None);
    let sl = pl.slots.unwrap();
    assert_eq!((sl.used_p, sl.max_p, sl.used_s, sl.max_s), (3, 4, 1, 2));
    assert_eq!((sl.open_p(), sl.open_s()), (1, 1));

    // Реальный Сумеречное кольцо (RU): +1 допустимых свойств-префиксов / -1 допустимых свойств-суффиксов -> 4P / 2S
    let dusk_ru = "\
Класс предмета: Кольца
Редкость: Редкий
Сумрачная петля
Сумеречное кольцо
--------
Уровень предмета: 82
--------
{ Собственное свойство }
+1 допустимых свойств-префиксов
{ Собственное свойство }
-1 допустимых свойств-суффиксов
--------
{ Префикс \"Fecund\" (Уровень: 1) }
+115(100-119) к максимуму здоровья
{ Префикс \"Glinting\" (Уровень: 1) }
Добавляет от 14(12-16) до 26(23-29) физического урона к атакам
{ Префикс \"Flaming\" (Уровень: 2) }
Добавляет от 18(15-20) до 32(28-36) урона от огня к атакам
{ Суффикс \"of the Rainbow\" (Уровень: 1) }
+14(13-15)% к сопротивлению всем стихиям
{ Суффикс \"of the Volcano\" (Уровень: 2) }
+38(36-40)% к сопротивлению огню";
    let it = parse(&p, dusk_ru).unwrap();
    let minus_ru = it.lines.iter().find(|l| l.text.contains("свойств-суффиксов")).and_then(|l| l.found.as_ref()).unwrap();
    assert_eq!(minus_ru.value, Some(-1.0));
    let pl = plan(&p, &it, 0.1, None);
    let sl = pl.slots.unwrap();
    assert_eq!((sl.used_p, sl.max_p, sl.used_s, sl.max_s), (3, 4, 2, 2));
    assert_eq!((sl.open_p(), sl.open_s()), (1, 0));

    // Волшебное Dusk Ring: 1+1 = 2P, 1-1 = 0S (никогда не уходит ниже нуля)
    let dusk_magic = "\
Item Class: Rings
Rarity: Magic
Fecund Dusk Ring
--------
Item Level: 82
--------
{ Implicit Modifier }
+1 Prefix Modifier allowed
{ Implicit Modifier }
-1 Suffix Modifier allowed
--------
{ Prefix Modifier \"Fecund\" (Tier: 1) — Life }
+115(100-119) to maximum Life";
    let it = parse(&p, dusk_magic).unwrap();
    let sl = plan(&p, &it, 0.1, None).slots.unwrap();
    assert_eq!((sl.max_p, sl.max_s, sl.open_p(), sl.open_s()), (2, 0, 1, 0));

    // Редкий самоцвет (2/2): 2P + 1S -> 0P / 1S
    let jewel = "\
Item Class: Jewels
Rarity: Rare
Spirit Shard
Sapphire
--------
Item Level: 68
--------
{ Prefix Modifier \"A\" (Tier: 1) }
18(15-20)% increased maximum Energy Shield
{ Prefix Modifier \"B\" (Tier: 1) }
Damage Penetrates 12(10-15)% Cold Resistance
{ Suffix Modifier \"C\" (Tier: 1) }
15(12-15)% increased Critical Hit Chance for Spells";
    let it = parse(&p, jewel).unwrap();
    let sl = plan(&p, &it, 0.1, None).slots.unwrap();
    assert_eq!((sl.max_p, sl.max_s, sl.open_p(), sl.open_s()), (2, 2, 0, 1));

    // Редкая плитка (2/2, неосквернённая): 1P + 2S -> 1P / 0S, автовыбор выключен
    let tablet = "\
Item Class: Tablet
Rarity: Rare
Planar Challenge
Delirium Precursor Tablet
--------
Item Level: 82
--------
{ Prefix Modifier \"Breeding\" (Tier: 1) }
7(4-10)% increased Pack Size in Map
{ Suffix Modifier \"of the Simulacrum\" (Tier: 1) }
6(10-30)% increased Stack size of Simulacrum Splinters found in Map
{ Suffix Modifier \"of Phobia\" (Tier: 1) }
Delirium Encounters in Map are 5(10-30)% more likely to spawn Unique Bosses";
    let it = parse(&p, tablet).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let sl = pl.slots.unwrap();
    assert_eq!((sl.max_p, sl.max_s, sl.open_p(), sl.open_s()), (2, 2, 1, 0));
    assert!(!pl.has_open_slots());

    // Неизменяемые состояния (Corrupted / Mirrored / Sanctified / Unidentified) и уники/карты/флаконы/обереги: slots = None
    for tail in ["Corrupted", "Mirrored", "Sanctified"] {
        let locked = format!("{jewel}\n--------\n{tail}");
        let it = parse(&p, &locked).unwrap();
        let pl = plan(&p, &it, 0.1, None);
        assert!(pl.slots.is_none() && !pl.rows.iter().any(|r| r.sect == Sect::Slots), "{tail}");
    }
    for name in ["NormalItem", "UniqueItem", "RareMap", "CharmQuality", "UnidentifiedBase", "HighCritWeapon"] {
        let it = parse(&p, samples(EN).into_iter().find(|(n, _)| *n == name).unwrap().1).unwrap();
        let pl = plan(&p, &it, 0.1, None);
        assert!(!pl.rows.iter().any(|r| r.sect == Sect::Slots), "{name}");
    }

    // `sword.txt` (2P + 4S = 6 модов): защита по сумме `open_total` не даёт ложно открыть префикс
    let sword = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &sword, 0.1, None);
    assert_eq!(pl.slots.map(|s| (s.open_p(), s.open_s())), Some((0, 0)));
    assert!(!pl.rows.iter().any(|r| r.sect == Sect::Slots));
}

/// Умный автовыбор свободных слотов: включается на сильных Magic-базах, топовых Rare-крафтах, 3-мод самоцветах
/// и расколотых базах, но НЕ включается на обычных проходных рарниках и низком ilvl.
#[test]
fn smart_auto_pick_open_slots() {
    let p = Pack::load();
    let slot_state = |pl: &Plan| -> Option<(bool, f32)> {
        pl.rows.iter().find(|r| r.sect == Sect::Slots).map(|r| {
            assert_eq!(r.target, Target::Stat(vec!["pseudo.pseudo_number_of_empty_affix_mods".into()]));
            (r.on, r.value.unwrap_or(0.0))
        })
    };

    // 1. Проходные рарники из samples_en.txt: кнопка есть, но автовыбор ВЫКЛ
    for name in ["RareItem", "RareWithImplicit", "WandRareItem", "TwoImplicitItem"] {
        let it = parse(&p, samples(EN).into_iter().find(|(n, _)| *n == name).unwrap().1).unwrap();
        let pl = plan(&p, &it, 0.1, None);
        assert_eq!(pl.rows.iter().filter(|r| r.sect == Sect::Slots).count(), 1, "{name} должен иметь одну кнопку свободных аффиксов");
        assert!(!pl.has_open_slots(), "{name} не должен включать свободные аффиксы автоматически");
    }

    // 2. Синий амулет ilvl 82 с одним +3 к умениям чар (0P/1S) -> авто Свободный префикс
    let magic_amulet = "\
Item Class: Amulets
Rarity: Magic
Gold Amulet of the Sorcerer
--------
Item Level: 82
--------
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills";
    let pl = plan(&p, &parse(&p, magic_amulet).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 1.0)));

    // 3. Синие сапоги ilvl 82 с 35% бега (1P/0S) -> авто Свободный суффикс
    let magic_boots = "\
Item Class: Boots
Rarity: Magic
Cheetah's Sekhema Sandals
--------
Energy Shield: 62
--------
Item Level: 82
--------
{ Prefix Modifier \"Cheetah's\" (Tier: 1) — Speed }
35% increased Movement Speed";
    let pl = plan(&p, &parse(&p, magic_boots).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 1.0)));

    // 4. Синий лук ilvl 82 с одним T1 Merciless %Phys (1P/0S) -> авто Свободный суффикс (через pDPS Prop)
    let magic_bow = "\
Item Class: Bows
Rarity: Magic
Merciless Obliterator Bow
--------
Physical Damage: 240-440 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.20
--------
Item Level: 82
--------
{ Prefix Modifier \"Merciless\" (Tier: 1) — Damage, Physical, Attack }
175(170-179)% increased Physical Damage";
    let pl = plan(&p, &parse(&p, magic_bow).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 1.0)));

    // 5. 5-мод endgame амулет ilvl 81 (2P/3S) -> авто Свободный префикс
    let rare_amulet = "\
Item Class: Amulets
Rarity: Rare
Spirit Collar
Gold Amulet
--------
Item Level: 81
--------
{ Prefix Modifier \"Sovereign\" (Tier: 1) }
+48(46-50) to Spirit
{ Prefix Modifier \"Incanter's\" (Tier: 1) — Damage, Caster }
29(27-30)% increased Spell Damage
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of Finesse\" (Tier: 2) — Caster, Speed }
18(17-19)% increased Cast Speed
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance";
    let pl = plan(&p, &parse(&p, rare_amulet).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 1.0)));

    // Тот же амулет, но ilvl 68 -> автовыбор выключен
    let low_amulet = rare_amulet.replace("Item Level: 81", "Item Level: 68");
    let pl = plan(&p, &parse(&p, &low_amulet).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((false, 1.0)));

    // 6. 3-мод редкий самоцвет (даже ilvl 68!) -> авто Свободный суффикс
    let jewel = "\
Item Class: Jewels
Rarity: Rare
Spirit Shard
Sapphire
--------
Item Level: 68
--------
{ Prefix Modifier \"A\" (Tier: 1) }
18(15-20)% increased maximum Energy Shield
{ Prefix Modifier \"B\" (Tier: 1) }
Damage Penetrates 12(10-15)% Cold Resistance
{ Suffix Modifier \"C\" (Tier: 1) }
15(12-15)% increased Critical Hit Chance for Spells";
    let pl = plan(&p, &parse(&p, jewel).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 1.0)));

    // 7. 4-мод расколотый лук ilvl 82 (2P/2S) -> авто ОБЕ стороны
    let fractured_bow = "\
Item Class: Bows
Rarity: Rare
Viper String
Obliterator Bow
--------
Physical Damage: 320-580 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.44 (augmented)
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Flaring\" (Tier: 1) — Damage, Physical, Attack }
Adds 38(26-39) to 64(44-66) Physical Damage
{ Prefix Modifier \"Merciless\" (Tier: 1) — Damage, Physical, Attack }
175(170-179)% increased Physical Damage
{ Suffix Modifier \"of Infamy\" (Tier: 1) — Attack, Speed }
25(23-25)% increased Attack Speed
{ Suffix Modifier \"of Radiance\" (Tier: 5) — Attack }
+40(30-50) to Accuracy Rating";
    let pl = plan(&p, &parse(&p, fractured_bow).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 2.0)));

    // 8. 4-мод кольцо 2P/2S с 2 топовыми префиксами + 2 мусорных суффикса -> авто только Префикс
    let ring_2p = "\
Item Class: Rings
Rarity: Rare
Blood Coil
Sapphire Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Fecund\" (Tier: 1) — Life }
+115(100-119) to maximum Life
{ Prefix Modifier \"Glinting\" (Tier: 1) — Damage, Physical, Attack }
Adds 15(12-16) to 28(23-29) Physical Damage to Attacks
{ Suffix Modifier \"of Steel Skin\" (Tier: 6) }
+80(73-97) to Stun Threshold
{ Suffix Modifier \"of Radiance\" (Tier: 5) }
+45(30-50) to Accuracy Rating";
    let pl = plan(&p, &parse(&p, ring_2p).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 2.0)));

    // 9. Слитые 2×T1 физ-префиксы (Merciless + Dictator's, 2P/0S) -> авто Префикс (дополнительный T1 учтён!)
    let phys_2p = "\
Item Class: Bows
Rarity: Rare
Doom Bow
Obliterator Bow
--------
Physical Damage: 310-560 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.20
--------
Item Level: 82
--------
{ Prefix Modifier \"Merciless\" (Tier: 1) — Damage, Physical, Attack }
175(170-179)% increased Physical Damage
{ Prefix Modifier \"Dictator's\" (Tier: 1) — Damage, Physical, Attack }
78(75-79)% increased Physical Damage
+190(175-200) to Accuracy Rating";
    let pl = plan(&p, &parse(&p, phys_2p).unwrap(), 0.1, None);
    assert_eq!(slot_state(&pl), Some((true, 4.0)));
}

/// Безопасное ослабление, сохранение `min` при смене режимов, клампинг в `Picks`/`keep`
/// и проверка кнопки «Показать похожие» (`Act::Similar`) при ручном выборе через `Desk` и `Client`.
#[test]
fn open_slots_relax_first_picks_clamp_and_similar_button() {
    let p = Pack::load();
    let shop = Shop::default();
    let amulet_text = "\
Item Class: Amulets
Rarity: Rare
Spirit Collar
Gold Amulet
--------
Item Level: 81
--------
{ Prefix Modifier \"Sovereign\" (Tier: 1) }
+48(46-50) to Spirit
{ Prefix Modifier \"Incanter's\" (Tier: 1) — Damage, Caster }
29(27-30)% increased Spell Damage
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of Finesse\" (Tier: 2) — Caster, Speed }
18(17-19)% increased Cast Speed
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance";
    let it = parse(&p, amulet_text).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    assert!(pl.has_open_slots() && pl.levels() == 4);

    // Проверка 4 ступеней ослабления: level 1 снимает ТОЛЬКО свободный слот, сохраняя все реальные моды в `and`
    let q0 = pl.query(&it, &shop, 0);
    let q1 = pl.query(&it, &shop, 1);
    let q2 = pl.query(&it, &shop, 2);
    let q3 = pl.query(&it, &shop, 3);
    let s0 = &q0["query"]["stats"][0];
    let s1 = &q1["query"]["stats"][0];
    let s2 = &q2["query"]["stats"][0];
    let s3 = &q3["query"]["stats"][0];
    assert_eq!(s0["type"], "and");
    assert_eq!(s1["type"], "and");
    assert_eq!(s2["type"], "count");
    assert_eq!(s3["type"], "and");
    assert!(q0.to_string().contains("pseudo_number_of_empty_affix_mods"));
    for q in [&q1, &q2, &q3] {
        assert!(!q.to_string().contains("pseudo_number_of_empty_affix_mods"));
    }
    let n0 = s0["filters"].as_array().unwrap().len();
    let n1 = s1["filters"].as_array().unwrap().len();
    assert_eq!(n0, n1 + 1); // ровно минус 1 пустой слот, все реальные статы сохранены
    assert_eq!(s2["value"]["min"], (n1 - 1) as u64);
    assert_eq!(s3["filters"].as_array().unwrap().len(), 2);

    // 1-модовая синяя база: level 1 == level 2 == level 3 -> Client пропускает дубли и шлёт всего 2 POST
    let magic_amulet = parse(&p, "Item Class: Amulets\nRarity: Magic\nGold Amulet of the Sorcerer\n--------\nItem Level: 82\n--------\n{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }\n+3 to Level of all Spell Skills\n").unwrap();
    let mpl = plan(&p, &magic_amulet, 0.1, None);
    assert_eq!(mpl.levels(), 4);
    assert_eq!(mpl.query(&magic_amulet, &shop, 1), mpl.query(&magic_amulet, &shop, 2));
    assert_eq!(mpl.query(&magic_amulet, &shop, 1), mpl.query(&magic_amulet, &shop, 3));
    let hm = Fake::new(1);
    let fm = Client::default().first(&hm, "L", &mpl, &magic_amulet, &shop).unwrap();
    let posts: Vec<_> = hm.log.borrow().iter().filter(|x| x.0.starts_with("POST")).cloned().collect();
    assert_eq!((fm.relaxed, posts.len()), (1, 2));
    assert!(posts[0].1.contains("pseudo_number_of_empty_affix_mods"));
    assert!(!posts[1].1.contains("pseudo_number_of_empty_affix_mods"));

    // Смена режимов и восстановление из `Picks` / `keep`: по умолчанию `min == open` (а не 1!),
    // ручное снижение сохраняется при смене пресета и клампится в `1..=open`
    let ring = parse(&p, samples(EN).into_iter().find(|(n, _)| *n == "RareWithImplicit").unwrap().1).unwrap();
    let mut rpl = plan(&p, &ring, 0.1, None); // open_total == 2
    let idx = rpl.rows.iter().position(|r| r.sect == Sect::Slots).unwrap();
    assert_eq!((rpl.rows[idx].value, rpl.rows[idx].min), (Some(2.0), Some(2.0)));
    rpl.rows[idx].on = true;
    for preset in [Preset::Exact, Preset::Wide, Preset::Quick] {
        rpl.range(preset);
        assert_eq!(rpl.rows[idx].min, Some(2.0), "{preset:?}");
    }
    rpl.rows[idx].min = Some(1.0);
    for preset in [Preset::Exact, Preset::Wide, Preset::Quick] {
        rpl.range(preset);
        assert_eq!(rpl.rows[idx].min, Some(1.0), "{preset:?}");
    }
    let mut picks = Picks::default();
    let now = Instant::now();
    picks.settle("ring".into(), &mut rpl, now);
    let mut restored = plan(&p, &ring, 0.1, None);
    restored.rows[idx].min = Some(9.0);
    restored.rows[idx].max = Some(9.0);
    picks.settle("ring".into(), &mut restored, now + Duration::from_secs(10));
    assert_eq!((restored.rows[idx].on, restored.rows[idx].min, restored.rows[idx].max), (true, Some(2.0), None));
    let mut none_min = plan(&p, &ring, 0.1, None);
    none_min.rows[idx].min = None;
    picks.settle("ring".into(), &mut none_min, now + Duration::from_secs(15));
    assert_eq!((none_min.rows[idx].on, none_min.rows[idx].min), (true, Some(2.0)));
    let mut bad_old = restored.clone();
    bad_old.rows[idx].min = Some(0.0);
    let mut kept = plan(&p, &ring, 0.1, None);
    kept.keep(&bad_old);
    assert_eq!((kept.rows[idx].on, kept.rows[idx].min, kept.rows[idx].max), (true, Some(1.0), None));

    // Реальный 2-модовый редкий посох (0P/2S -> 4 свободных): по умолчанию ищет `min: 4`, а не `min: 1`
    let staff_2mod = "\
Класс предмета: Посохи
Редкость: Редкий
Гипнотическое заклинание
Освящённый посох
--------
Требуется: Уровень 60
--------
Уровень предмета: 82
--------
Дарует умение: Освящение 18 уровня
--------
{ Суффикс \"of the Blizzard\" (Уровень: 1) }
77(75-85)% повышение скорости накопления шкалы заморозки
{ Суффикс \"of the Mind\" (Уровень: 3) }
69(60-74)% повышение скорости регенерации маны";
    let staff = parse(&p, staff_2mod).unwrap();
    let mut spl = plan(&p, &staff, 0.1, None);
    let sidx = spl.rows.iter().position(|r| r.sect == Sect::Slots).unwrap();
    assert_eq!((spl.slots.unwrap().open_total(), spl.rows[sidx].value, spl.rows[sidx].min), (4, Some(4.0), Some(4.0)));
    spl.rows[sidx].on = true;
    let sq = spl.query(&staff, &shop, 0);
    let empty_f = sq["query"]["stats"][0]["filters"].as_array().unwrap().iter().find(|f| f["id"] == "pseudo.pseudo_number_of_empty_affix_mods").unwrap();
    assert_eq!(empty_f["value"], serde_json::json!({"min": 4}));

    // Кнопка «Показать похожие» (`Act::Similar`) при ручном выборе (`chosen == true`, `levels() == 1`)
    // обходит лимит `Ask` и вызывает `level = 1` (снятие пустого слота с сохранением всех реальных статов)
    struct CritHttp {
        inner: Fake,
    }
    impl Http for CritHttp {
        fn send(&self, m: &str, h: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
            let mut r = self.inner.send(m, h, path, body)?;
            if m == "POST" {
                r.headers = vec![
                    ("x-rate-limit-rules".into(), "Ip".into()),
                    ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,600:21600:3600".into()),
                    ("x-rate-limit-ip-state".into(), "1:10:0,14:60:0,14:300:0,14:21600:0".into()),
                ];
            }
            Ok(r)
        }
    }
    let mut manual = plan(&p, &it, 0.1, None);
    manual.chosen = true;
    assert_eq!((manual.strict(), manual.levels()), (true, 1));
    // 1-й POST пустой (ручной level 0 -> 14/15), 2-й POST — «Показать похожие» сразу бьёт в level 1 (последний слот 15/15) и находит лоты!
    let ch = CritHttp { inner: Fake::new(1) };
    let mut desk = Desk::default();
    let f0 = desk.search(&ch, "L", &manual, &it, &shop, How::Click).unwrap();
    assert_eq!((f0.total, f0.relaxed), (0, 0));
    // Теперь лимит 14/15: автопоиск упёрся бы в `Ask`
    assert_eq!(desk.search(&ch, "L2", &manual, &it, &shop, How::Auto).err(), Some(Trouble::Ask));
    // Игрок жмёт «Показать похожие» -> `similar = true`, `How::Fresh` -> обходит `Ask`, пропускает повторный level 0 и вызывает level 1!
    manual.similar = true;
    assert_eq!((manual.strict(), manual.levels()), (false, 4));
    let f1 = desk.search(&ch, "L", &manual, &it, &shop, How::Fresh).unwrap();
    assert_eq!((f1.relaxed, f1.total, f1.list.len()), (1, 141, 20));
    let posts: Vec<_> = ch.inner.log.borrow().iter().filter(|x| x.0.starts_with("POST")).cloned().collect();
    assert_eq!(posts.len(), 2);
    assert!(posts[0].1.contains("pseudo_number_of_empty_affix_mods"));
    assert!(!posts[1].1.contains("pseudo_number_of_empty_affix_mods"));
    assert_eq!(posts[1].1, manual.query(&it, &shop, 1).to_string());
}

fn fetch_json(ids: &[u32]) -> Vec<u8> {
    let items: Vec<serde_json::Value> = ids
        .iter()
        .map(|&id| {
            serde_json::json!({
                "listing": {
                    "price": {"amount": id as f64, "currency": "exalted"},
                    "account": {"name": format!("seller_{id}")},
                    "indexed": "2026-12-27T12:00:00Z"
                },
                "item": {"ilvl": 80, "extended": {}}
            })
        })
        .collect();
    serde_json::json!({"result": items}).to_string().into_bytes()
}

fn fetch_headers(state: &str) -> Vec<(String, String)> {
    vec![
        ("x-rate-limit-rules".into(), "Ip".into()),
        ("x-rate-limit-ip".into(), "12:4:10,16:12:300".into()),
        ("x-rate-limit-ip-state".into(), state.into()),
    ]
}

fn parse_ids_from_path(path: &str) -> Vec<u32> {
    let after = path.split("/fetch/").nth(1).unwrap_or("");
    let list = after.split('?').next().unwrap_or("");
    list.split(',').filter_map(|x| x.parse::<u32>().ok()).collect()
}

#[test]
fn parallel_fetch_cold_then_warm_and_reset() {
    use std::sync::{Arc, Barrier, Mutex};
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();

    struct ParHttp {
        log: Mutex<Vec<String>>,
        many_calls: Mutex<usize>,
        barrier: Option<Arc<Barrier>>,
        total_ids: usize,
        fetch_state: &'static str,
    }
    impl Http for ParHttp {
        fn send(&self, m: &str, h: &str, path: &str, _body: Option<&str>) -> Result<Resp, String> {
            self.log.lock().unwrap().push(format!("SEND {m} {h}{path}"));
            if m == "POST" {
                let ids: Vec<String> = (1..=self.total_ids).map(|i| i.to_string()).collect();
                let body = serde_json::json!({"id": "P1", "result": ids, "total": self.total_ids}).to_string();
                Ok(Resp { status: 200, headers: vec![], body: body.into_bytes() })
            } else {
                let ids = parse_ids_from_path(path);
                Ok(Resp { status: 200, headers: fetch_headers(self.fetch_state), body: fetch_json(&ids) })
            }
        }

        fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
            *self.many_calls.lock().unwrap() += 1;
            let bar = self.barrier.clone();
            let state = self.fetch_state;
            std::thread::scope(|s| {
                let handles: Vec<_> = reqs
                    .iter()
                    .map(|&(m, h, path, _)| {
                        self.log.lock().unwrap().push(format!("MANY {m} {h}{path}"));
                        let bar = bar.clone();
                        let ids = parse_ids_from_path(path);
                        s.spawn(move || {
                            if let Some(b) = bar {
                                b.wait();
                            }
                            Ok(Resp { status: 200, headers: fetch_headers(state), body: fetch_json(&ids) })
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            })
        }
    }

    let h = ParHttp {
        log: Mutex::new(vec![]),
        many_calls: Mutex::new(0),
        barrier: Some(Arc::new(Barrier::new(2))),
        total_ids: 25,
        fetch_state: "1:4:0,1:12:0",
    };
    let mut desk = Desk::default();
    // 1. Холодный старт: fetch-лимитер ещё не обучен -> идёт последовательно через send()
    let f1 = desk.search(&h, "L1", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!(f1.list.len(), 20);
    assert_eq!(*h.many_calls.lock().unwrap(), 0);
    // 2. Тёплый поиск: лимитер обучен и хватает слотов -> идёт параллельно (Barrier(2) гарантирует одновременность!)
    let f2 = desk.search(&h, "L2", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!(f2.list.len(), 20);
    assert_eq!(*h.many_calls.lock().unwrap(), 1);
    let amounts: Vec<u32> = f2.list.iter().map(|l| l.amount as u32).collect();
    assert_eq!(amounts, (1..=20).collect::<Vec<_>>());
    assert_eq!(f2.more(), true);

    // 3. Неполная вторая пачка (14 IDs -> 10 + 4) и мало результатов (<= 10 -> один GET)
    let h14 = ParHttp {
        log: Mutex::new(vec![]),
        many_calls: Mutex::new(0),
        barrier: Some(Arc::new(Barrier::new(2))),
        total_ids: 14,
        fetch_state: "1:4:0,1:12:0",
    };
    let f14 = desk.search(&h14, "L3", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!((f14.list.len(), f14.more(), *h14.many_calls.lock().unwrap()), (14, false, 1));
    let amounts14: Vec<u32> = f14.list.iter().map(|l| l.amount as u32).collect();
    assert_eq!(amounts14, (1..=14).collect::<Vec<_>>());

    let h7 = ParHttp {
        log: Mutex::new(vec![]),
        many_calls: Mutex::new(0),
        barrier: None,
        total_ids: 7,
        fetch_state: "1:4:0,1:12:0",
    };
    let f7 = desk.search(&h7, "L4", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!((f7.list.len(), f7.more(), *h7.many_calls.lock().unwrap()), (7, false, 0));

    // 4. Reset сбрасывает learned -> первый поиск после reset снова последовательный
    desk.reset_limit();
    let h_reset = ParHttp {
        log: Mutex::new(vec![]),
        many_calls: Mutex::new(0),
        barrier: Some(Arc::new(Barrier::new(2))),
        total_ids: 25,
        fetch_state: "1:4:0,1:12:0",
    };
    let fr = desk.search(&h_reset, "L5", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!((fr.list.len(), *h_reset.many_calls.lock().unwrap()), (20, 0));
}

#[test]
fn parallel_fetch_slot_fallback_and_r2_429_guards_next_search() {
    use std::cell::RefCell;
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();

    struct StepHttp {
        log: RefCell<Vec<String>>,
        many_calls: RefCell<usize>,
        mode: RefCell<&'static str>,
    }
    impl Http for StepHttp {
        fn send(&self, m: &str, h: &str, path: &str, _body: Option<&str>) -> Result<Resp, String> {
            self.log.borrow_mut().push(format!("SEND {m} {h}{path}"));
            if m == "POST" {
                let ids: Vec<String> = (1..=25).map(|i| i.to_string()).collect();
                return Ok(Resp { status: 200, headers: vec![], body: serde_json::json!({"id": "Q", "result": ids, "total": 25}).to_string().into_bytes() });
            }
            let ids = parse_ids_from_path(path);
            let mode = *self.mode.borrow();
            let st = if mode == "tight1" { "11:4:0,15:12:0" } else { "1:4:0,1:12:0" };
            Ok(Resp { status: 200, headers: fetch_headers(st), body: fetch_json(&ids) })
        }

        fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
            *self.many_calls.borrow_mut() += 1;
            let mode = *self.mode.borrow();
            reqs.iter()
                .enumerate()
                .map(|(i, &(m, h, path, _))| {
                    self.log.borrow_mut().push(format!("MANY[{i}] {m} {h}{path}"));
                    let ids = parse_ids_from_path(path);
                    if i == 1 && mode == "r2_429" {
                        let mut hdrs = fetch_headers("12:4:60,16:12:60");
                        hdrs.push(("retry-after".into(), "60".into()));
                        Ok(Resp { status: 429, headers: hdrs, body: b"{}".to_vec() })
                    } else if i == 1 && mode == "r2_503" {
                        Ok(Resp { status: 503, headers: vec![], body: b"down".to_vec() })
                    } else {
                        Ok(Resp { status: 200, headers: fetch_headers("2:4:0,2:12:0"), body: fetch_json(&ids) })
                    }
                })
                .collect()
        }
    }

    let h = StepHttp { log: RefCell::new(vec![]), many_calls: RefCell::new(0), mode: RefCell::new("tight1") };
    let mut desk = Desk::default();
    // Прогреваем: первый поиск учит лимитер, оставляя ровно 1 свободный слот (11/12 и 15/16)
    let _ = desk.search(&h, "L0", &pl, &it, &shop, How::Click).unwrap();
    // Теперь остался 1 слот (can_fit(2) == false): не должно быть параллельного вызова!
    let _ = desk.search(&h, "L1", &pl, &it, &shop, How::Click);
    assert_eq!(*h.many_calls.borrow(), 0);

    // Сброс и чистый прогрев для теста r2 = 503 и r2 = 429
    desk.reset_limit();
    *h.mode.borrow_mut() = "ok";
    let _ = desk.search(&h, "L2", &pl, &it, &shop, How::Click).unwrap();

    // r1 = 200, r2 = 503 -> возвращается 10 лотов, 10..20 остаются в f.rest, 3-го GET нет
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "r2_503";
    let f503 = desk.search(&h, "L3", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!((f503.list.len(), f503.more()), (10, true));
    assert_eq!(h.log.borrow().iter().filter(|l| l.contains("GET")).count(), 2);
    assert!(desk.client.fetch_warn.as_deref().is_some_and(|w| w.contains("status=503")));

    // r1 = 200, r2 = 429 -> возвращается 10 лотов, 3-го GET нет, fetch_warn содержит 429,
    // pace() возвращает None, а следующий поиск НЕ тратит POST /search и сразу отдаёт Limit!
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "r2_429";
    let f429 = desk.search(&h, "L4", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!((f429.list.len(), f429.more()), (10, true));
    assert_eq!(h.log.borrow().iter().filter(|l| l.contains("GET")).count(), 2);
    assert!(desk.client.fetch_warn.as_deref().is_some_and(|w| w.contains("status=429")));
    assert!(desk.client.fetch_blocked(Instant::now()));
    assert_eq!(desk.pace(Instant::now()), None);

    h.log.borrow_mut().clear();
    let next = desk.search(&h, "L5", &pl, &it, &shop, How::Auto);
    assert!(matches!(next, Err(Trouble::Limit(_))));
    assert!(h.log.borrow().is_empty(), "не должен тратить POST при заблокированном /fetch");
}

#[test]
fn parallel_fetch_r1_failover_and_cross_batch_429_no_retry() {
    use std::cell::RefCell;
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();

    struct CrossHttp {
        log: RefCell<Vec<String>>,
        mode: RefCell<&'static str>,
    }
    impl Http for CrossHttp {
        fn send(&self, m: &str, h: &str, path: &str, _body: Option<&str>) -> Result<Resp, String> {
            self.log.borrow_mut().push(format!("SEND {m} {h}{path}"));
            if m == "POST" {
                let ids: Vec<String> = (1..=30).map(|i| i.to_string()).collect();
                return Ok(Resp { status: 200, headers: vec![], body: serde_json::json!({"id": "X1", "result": ids, "total": 30}).to_string().into_bytes() });
            }
            let ids = parse_ids_from_path(path);
            Ok(Resp { status: 200, headers: fetch_headers("1:4:0,1:12:0"), body: fetch_json(&ids) })
        }

        fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
            let mode = *self.mode.borrow();
            reqs.iter()
                .enumerate()
                .map(|(i, &(m, h, path, _))| {
                    self.log.borrow_mut().push(format!("MANY[{i}] {m} {h}{path}"));
                    let ids = parse_ids_from_path(path);
                    match (mode, i) {
                        ("r1_503_r2_429", 0) => Ok(Resp { status: 503, headers: vec![], body: b"down".to_vec() }),
                        ("r1_503_r2_429", 1) => {
                            let mut hdrs = fetch_headers("12:4:60,16:12:60");
                            hdrs.push(("retry-after".into(), "60".into()));
                            Ok(Resp { status: 429, headers: hdrs, body: b"{}".to_vec() })
                        }
                        ("r1_503_r2_200", 0) => Ok(Resp { status: 503, headers: vec![], body: b"down".to_vec() }),
                        ("r1_429_part", 0) => {
                            let mut hdrs = fetch_headers("2:4:1,2:12:1");
                            hdrs.push(("retry-after".into(), "1".into()));
                            Ok(Resp { status: 429, headers: hdrs, body: b"{}".to_vec() })
                        }
                        _ => Ok(Resp { status: 200, headers: fetch_headers("2:4:0,2:12:0"), body: fetch_json(&ids) }),
                    }
                })
                .collect()
        }
    }

    let h = CrossHttp { log: RefCell::new(vec![]), mode: RefCell::new("warm") };
    let mut desk = Desk::default();
    let _ = desk.search(&h, "W0", &pl, &it, &shop, How::Click).unwrap();

    // 1. r1 = 503, r2 = 200 -> повтор ТОЛЬКО ids1 на 1 - host, склейка всех 20 лотов по порядку, f.host обновлён
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "r1_503_r2_200";
    let f = desk.search(&h, "W1", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!(f.list.len(), 20);
    let amounts: Vec<u32> = f.list.iter().map(|l| l.amount as u32).collect();
    assert_eq!(amounts, (1..=20).collect::<Vec<_>>());
    let retries: Vec<_> = h.log.borrow().iter().filter(|l| l.starts_with("SEND GET")).cloned().collect();
    assert_eq!(retries.len(), 1);
    assert!(retries[0].contains("pathofexile2.com/api/trade/fetch/1,2,3,4,5,6,7,8,9,10"));
    // «Показать ещё 10» тоже идёт сразу на рабочий второй хост
    h.log.borrow_mut().clear();
    let fm = desk.more(&h, f).unwrap();
    assert_eq!(fm.list.len(), 30);
    assert!(h.log.borrow()[0].contains("pathofexile2.com"));

    // 2. r1 = 503, r2 = 429 -> НИКАКОГО повтора r1 поверх активного 429!
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "r1_503_r2_429";
    let err = desk.search(&h, "W2", &pl, &it, &shop, How::Click);
    assert!(matches!(err, Err(Trouble::Limit(_))));
    assert_eq!(h.log.borrow().iter().filter(|l| l.starts_with("SEND GET")).count(), 0);

    // 3. Истёкший self.until не пускает лишние запросы
    desk.reset_limit();
    *h.mode.borrow_mut() = "warm";
    let _ = desk.search(&h, "W3", &pl, &it, &shop, How::Click).unwrap();
    h.log.borrow_mut().clear();
    desk.client.until = Some(Instant::now() - Duration::from_secs(1));
    // проверяем через Desk::search с истёкшим until
    let late = desk.search(&h, "W4", &pl, &it, &shop, How::Click);
    assert!(matches!(late, Err(Trouble::Other(_))));
    assert!(h.log.borrow().is_empty());

    // 4. Part-восстановление в Desk::search после r1 = 429 -> без повторного POST, сразу 20 лотов
    desk.client.until = None;
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "r1_429_part";
    let r = desk.search(&h, "W5", &pl, &it, &shop, How::Click);
    assert!(matches!(r, Err(Trouble::Limit(_))));
    assert_eq!(h.log.borrow().iter().filter(|l| l.contains("POST")).count(), 1);
    std::thread::sleep(Duration::from_millis(1100));
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "warm";
    let ok = desk.search(&h, "W5", &pl, &it, &shop, How::Click).unwrap();
    assert_eq!(ok.list.len(), 20);
    assert_eq!(h.log.borrow().iter().filter(|l| l.contains("POST")).count(), 0);
}

#[test]
fn parallel_fetch_short_wait_until_retry_and_warn_priority() {
    use std::cell::RefCell;
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let shop = Shop::default();

    struct EdgeHttp {
        log: RefCell<Vec<String>>,
        many_calls: RefCell<usize>,
        short_gets: RefCell<usize>,
        mode: RefCell<&'static str>,
    }
    impl Http for EdgeHttp {
        fn send(&self, m: &str, h: &str, path: &str, _body: Option<&str>) -> Result<Resp, String> {
            self.log.borrow_mut().push(format!("SEND {m} {h}{path}"));
            if m == "POST" {
                let ids: Vec<String> = (1..=25).map(|i| i.to_string()).collect();
                return Ok(Resp { status: 200, headers: vec![], body: serde_json::json!({"id": "E1", "result": ids, "total": 25}).to_string().into_bytes() });
            }
            let ids = parse_ids_from_path(path);
            let mode = *self.mode.borrow();
            let hdrs = if mode == "short_win" {
                // Короткое окно 2 за 1 с: первый GET холодного старта длится 450 мс и возвращает 1:1:0,
                // чтобы 2 последовательных хита действительно легли в разные моменты времени.
                let n = {
                    let mut g = self.short_gets.borrow_mut();
                    *g += 1;
                    *g
                };
                if n == 1 {
                    std::thread::sleep(Duration::from_millis(450));
                }
                let used = if n == 1 { 1 } else { 2 };
                vec![
                    ("x-rate-limit-rules".into(), "Ip".into()),
                    ("x-rate-limit-ip".into(), "2:1:10,20:12:300".into()),
                    ("x-rate-limit-ip-state".into(), format!("{used}:1:0,{n}:12:0")),
                ]
            } else {
                fetch_headers("1:4:0,1:12:0")
            };
            Ok(Resp { status: 200, headers: hdrs, body: fetch_json(&ids) })
        }

        fn send_many(&self, reqs: &[(&str, &str, &str, Option<&str>)]) -> Vec<Result<Resp, String>> {
            *self.many_calls.borrow_mut() += 1;
            let mode = *self.mode.borrow();
            if mode == "slow_r1_503" {
                std::thread::sleep(Duration::from_millis(200));
            }
            reqs.iter()
                .enumerate()
                .map(|(i, &(m, h, path, _))| {
                    self.log.borrow_mut().push(format!("MANY[{i}] {m} {h}{path}"));
                    let ids = parse_ids_from_path(path);
                    match (mode, i) {
                        ("slow_r1_503", 0) => Ok(Resp { status: 503, headers: vec![], body: b"down".to_vec() }),
                        ("r1_429_r2_low", 0) => {
                            let mut hdrs = fetch_headers("2:4:60,2:12:60");
                            hdrs.push(("retry-after".into(), "60".into()));
                            Ok(Resp { status: 429, headers: hdrs, body: b"{}".to_vec() })
                        }
                        ("r1_429_r2_low", 1) => Ok(Resp { status: 200, headers: fetch_headers("11:4:0,15:12:0"), body: fetch_json(&ids) }),
                        _ => Ok(Resp { status: 200, headers: vec![("x-rate-limit-rules".into(), "Ip".into()), ("x-rate-limit-ip".into(), "2:1:10,20:12:300".into()), ("x-rate-limit-ip-state".into(), "2:1:0,4:12:0".into())], body: fetch_json(&ids) }),
                    }
                })
                .collect()
        }
    }

    // 1. Короткий fetch-wait (<= 4 с):
    //    1a) Последовательный холодный старт на окне 2:1 ставит 2 хита в разные моменты -> после сна wait()
    //        освобождается 1 слот, can_fit(2) == false -> безопасный последовательный фолбэк без 429.
    let h = EdgeHttp { log: RefCell::new(vec![]), many_calls: RefCell::new(0), short_gets: RefCell::new(0), mode: RefCell::new("short_win") };
    let mut c = Client::default();
    let f1 = c.search(&h, "S1", &pl, &it, &shop).unwrap();
    assert_eq!(f1.list.len(), 20);
    let t0 = Instant::now();
    let f2 = c.search(&h, "S2", &pl, &it, &shop).unwrap();
    assert_eq!(f2.list.len(), 20);
    assert!(t0.elapsed() >= Duration::from_millis(900));
    //    1b) После полного освобождения окна 2:1 (два параллельных хита из send_many с одной меткой времени)
    //        следующий поиск пережидает короткий wait <= 4 с и снова уходит в send_many параллельно!
    std::thread::sleep(Duration::from_millis(2100));
    let f2a = c.search(&h, "S2a", &pl, &it, &shop).unwrap();
    assert_eq!(f2a.list.len(), 20);
    let many_after_2a = *h.many_calls.borrow();
    assert_eq!(many_after_2a, 1);
    let t1 = Instant::now();
    let f2b = c.search(&h, "S2b", &pl, &it, &shop).unwrap();
    assert_eq!(f2b.list.len(), 20);
    assert!(t1.elapsed() >= Duration::from_millis(900));
    assert_eq!(*h.many_calls.borrow(), 2);

    // 2. Истёкший until прямо перед повтором r1 (r1 = 503 во время send_many, until истёк) -> 0 повторов SEND GET
    c.reset_limits();
    *h.mode.borrow_mut() = "warm";
    let _ = c.search(&h, "S3", &pl, &it, &shop).unwrap();
    h.log.borrow_mut().clear();
    *h.mode.borrow_mut() = "slow_r1_503";
    c.until = Some(Instant::now() + Duration::from_millis(100));
    let err = c.search(&h, "S4", &pl, &it, &shop);
    assert!(err.is_err());
    assert_eq!(h.log.borrow().iter().filter(|l| l.starts_with("SEND GET")).count(), 0);

    // 3. fetch_warn сохраняет более серьёзное предупреждение (r1 = 429 не затирается мягким r2 = 200 с остатком <= 2)
    c.until = None;
    c.fetch_warn = None;
    *h.mode.borrow_mut() = "r1_429_r2_low";
    let err = c.search(&h, "S5", &pl, &it, &shop);
    assert!(err.is_err());
    assert!(c.fetch_warn.as_deref().is_some_and(|w| w.starts_with("status=429")), "got {:?}", c.fetch_warn);
}




// ---------------------------------------------------------------- v6 распознавание книги экспедиции

/// Вспомогательный рынок со всеми уровневыми камнями и флюсами из pack.bin для проверки защиты цифр.
fn full_level_market(p: &Pack) -> Market {
    let mut items = vec![
        serde_json::json!({"name": "Divine Orb", "price_ex": 300, "total_vol_ex": 9000000}),
        serde_json::json!({"name": "Chaos Orb", "price_ex": 12, "total_vol_ex": 900000}),
        serde_json::json!({"name": "Iron Rune", "price_ex": 20, "total_vol_ex": 90000}),
        serde_json::json!({"name": "Greater Iron Rune", "price_ex": 4, "total_vol_ex": 90000}),
        serde_json::json!({"name": "Perfect Flux", "price_ex": 7575, "total_vol_ex": 900000}),
        serde_json::json!({"name": "Verisium", "price_ex": 0.03, "total_vol_ex": 90000}),
    ];
    let mut seen = std::collections::HashSet::new();
    for e in p.entries() {
        if (e.en.contains("(Level ") || e.en.contains("(Tier ")) && seen.insert(e.en) {
            items.push(serde_json::json!({"name": e.en, "price_ex": 10, "total_vol_ex": 10000}));
        }
    }
    let body = serde_json::json!({"league": "L", "latest_epoch": 5, "items": items}).to_string();
    Market::from_site(body.as_bytes()).unwrap()
}

#[test]
fn book_v6_dictionary_and_collisions() {
    let p = Pack::load();
    let m = full_level_market(&p);
    let names = Names::new(&p, &m);
    let one = |s: &str| {
        let w = line(s, 0.0, 0.0);
        let right = w.last().map_or(0.0, |w| w.x + w.w);
        scan::items(&names, &[w], right - 1.0..right + 1.0).into_iter().find(|f| !f.en.is_empty()).map(|f| f.en)
    };

    // Короткие слова 5..=7: нет двойного прыжка `cl->d + правка` (`Ocl Idol` не превращается в `Ox Idol`, `Dazcle` — в `Daze`).
    assert_eq!(one("Ocl Idol").as_deref(), Some("Owl Idol"));
    assert_eq!(one("Поддержка: Dazcle").as_deref(), Some("Dazzle (Support)"));
    assert_eq!(one("Nocturnc").as_deref(), Some("Nocturne"));

    // Асимметричная защита цифр: 1..2 визуальные цифры в словах без цифр работают, а уровни никогда не угадываются.
    assert_eq!(one("Сфера ха0са (1)").as_deref(), Some("Chaos Orb"));
    assert_eq!(one("Вери3ий (10)").as_deref(), Some("Verisium"));
    assert_eq!(one("Б0льшая руна 3елеза (1)").as_deref(), Some("Greater Iron Rune"));
    assert_eq!(one("Uncut Skill Gem (Level 2O)"), None);
    assert_eq!(one("Uncut Skill Gem (Level l9)"), None);
    assert_eq!(one("Uncut Spirit Gem (Level l4)"), None);
    assert_eq!(one("Неогранённый камснь духа (уровень 19)").as_deref(), Some("Uncut Spirit Gem (Level 19)"));

    // Близкие русские ядра душ на 1-символьной ошибке не путаются.
    assert_eq!(one("Ядро душ Чалатля"), None);

    // Римские тиры камней поддержки (`I -> l/1` и 1 опечатка в теле слова).
    assert_eq!(one("Support: Aftershock lI").as_deref(), Some("Aftershock II (Support)"));
    assert_eq!(one("Support: Aftersh0ck II").as_deref(), Some("Aftershock II (Support)"));
    assert_eq!(one("Support: Armour Brcak III").as_deref(), Some("Armour Break III (Support)"));
    assert_eq!(one("Support: Chain II1").as_deref(), Some("Chain III (Support)"));
    assert_eq!(one("Support: Bleed lV").as_deref(), Some("Bleed IV (Support)"));

    // `Names::tier()`: ведущий мусор `4)` + 1 визуальная опечатка в хвосте, но без пробоя уровневых камней.
    assert_eq!(one("4) Миал руна барьсра (1)").as_deref(), Some("Lesser Ward Rune"));
    assert_eq!(one("Gxxxxxr Iron Rune"), None);

    // Исчерпывающий тест коротких слов (5..=7) из pack.bin: 0 перепутываний на OCR-мутациях.
    let skel = |s: &str| -> String {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .map(|c| match c {
                'а' => 'a', 'в' => 'b', 'е' | 'ё' => 'e', 'к' => 'k', 'м' => 'm', 'н' => 'h', 'о' => 'o',
                'р' => 'p', 'с' => 'c', 'т' => 't', 'у' => 'y', 'х' => 'x', 'і' => 'i', 'й' => 'и', c => c,
            })
            .collect()
    };
    let mut exact_en: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut short_items: Vec<(String, String)> = vec![];
    for e in p.entries() {
        let keep = matches!(e.ns, Ns::Unique) || (e.ns == Ns::Item && trade_category(e.category).is_none());
        if !keep {
            continue;
        }
        for s in [e.en, e.ru] {
            let k = skel(s);
            if k.chars().count() >= 4 {
                exact_en.entry(k.clone()).or_insert_with(|| e.en.to_string());
                if (5..=7).contains(&k.chars().count()) {
                    short_items.push((e.en.to_string(), s.to_string()));
                }
            }
        }
    }
    let mut wrong = vec![];
    for (en, show) in &short_items {
        let chars: Vec<char> = show.chars().collect();
        for (idx, &ch) in chars.iter().enumerate() {
            if !ch.is_alphabetic() {
                continue;
            }
            for rep in ['о', 'с', 'и', 'п', 'л', 'c', 'o', 'l', 'm', 'd', '0', '3'] {
                if rep == ch.to_lowercase().next().unwrap_or(ch) {
                    continue;
                }
                let mut mutated = chars.clone();
                mutated[idx] = rep;
                let s: String = mutated.into_iter().collect();
                let mk = skel(&s);
                if exact_en.get(&mk).is_some_and(|other| other != en) {
                    continue;
                }
                if let Some(got) = one(&s) {
                    if !got.is_empty() && got != *en {
                        wrong.push(format!("{show} ({en}) -> {s} -> {got}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "коллизии коротких слов: {wrong:#?}");
}

#[test]
fn book_v6_glue_and_tail_crop_counts() {
    let (p, m) = (Pack::load(), rates());
    let names = Names::new(&p, &m);
    let one = |words: Vec<Word>| scan::items(&names, &[words], 0.0..2000.0).first().map(|f| (f.en.clone(), f.count, f.counted));

    // Многотокенная склейка `(50 000)`, `(1 000)`, `(1 25 0)`, `( 1 )`.
    assert_eq!(one(line("Веризий (50 000)", 0.0, 0.0)), Some(("Verisium".into(), 50000, true)));
    assert_eq!(one(line("Веризий (1 000)", 0.0, 0.0)), Some(("Verisium".into(), 1000, true)));
    assert_eq!(one(line("Веризий (1 25 0)", 0.0, 0.0)), Some(("Verisium".into(), 1250, true)));
    assert_eq!(one(line("Сфера хаоса ( 1 )", 0.0, 0.0)), Some(("Chaos Orb".into(), 1, true)));

    // Разрыв 1.7 * h (отдельная колонка) не должен склеиваться.
    let col_split = vec![
        Word { text: "(1".into(), x: 0.0, y: 0.0, w: 20.0, h: 20.0 },
        Word { text: "2)".into(), x: 54.0, y: 0.0, w: 20.0, h: 20.0 }, // gap = 34 = 1.7 * 20
    ];
    assert_eq!(scan::extract_tail_count("Chaos Orb", &[col_split]), Some(2));

    // Защита кропа хвоста `(Level 20)` от превращения `20)` в `count = 20`.
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("Level 20)", 0.0, 0.0)]), None);
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("(Level 20)", 0.0, 0.0)]), None);
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("vel 20)", 0.0, 0.0)]), None);
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("уровень 19)", 0.0, 0.0)]), None);
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("20) (2)", 0.0, 0.0)]), Some(2));
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("(2)", 0.0, 0.0)]), Some(2));
    assert_eq!(scan::extract_tail_count("Uncut Skill Gem (Level 20)", &[line("20) 2)", 0.0, 0.0)]), Some(2));
    assert_eq!(scan::extract_tail_count("Verisium", &[line("изий (50 000)", 0.0, 0.0)]), Some(50000));
    assert_eq!(scan::extract_tail_count("Verisium", &[line("(1 25 0)", 0.0, 0.0)]), Some(1250));
}

#[test]
fn book_v6_clean_chat_segmentation_and_compose_sheet() {
    let to_bgra = |rgba: &[u8]| -> Vec<u8> { rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect() };
    let img = crate::png::decode(include_bytes!("shots/book_one_row.png")).unwrap();
    let (w, h) = (img.w as usize, img.h as usize);
    let bgra = to_bgra(&img.px);

    // 1. Предфильтр отсекает однотонный бежевый экран даже при R >= 155, но пропускает книгу.
    assert!(scan::looks_like_book(&bgra, w, h));
    let flat_beige: Vec<u8> = [155u8, 178, 192, 255].repeat(400 * 600);
    assert!(!scan::looks_like_book(&flat_beige, 400, 600));

    // 2. Сегментация реального `book_one_row.png` с `capture_x0 = 0.045 * 1080` находит 1 текстовую полосу (нижний ярус 2-band).
    let cap_x0 = (1080.0 * 0.045) as usize;
    let layout = scan::segment_book(&bgra, w, h, 1080, cap_x0);
    assert_eq!(layout.rects.len(), 1, "layout={layout:?}");
    assert!((106..=114).contains(&layout.rects[0].y0), "y0={}", layout.rects[0].y0);
    assert!((134..=140).contains(&layout.rects[0].y1), "y1={}", layout.rects[0].y1);
    assert!(layout.card_right_part_x.is_some_and(|rx| (485..=493).contains(&rx)));

    // 3. `clean_chat_mask` на реальной текстовой полосе `book_one_row.png` даёт 0% ложных попаданий, в т.ч. при +15% яркости (ховер).
    let r = &layout.rects[0];
    let (sw, sh) = (r.x1 - r.x0, r.y1 - r.y0);
    let mut strip_bgra = Vec::with_capacity(sw * sh * 4);
    for y in r.y0..r.y1 {
        let off = (y * w + r.x0) * 4;
        strip_bgra.extend_from_slice(&bgra[off..off + sw * 4]);
    }
    let (mask_clean, _) = scan::clean_chat_mask(&strip_bgra, sw, sh, 16.0);
    assert_eq!(mask_clean.iter().filter(|&&m| m).count(), 0);

    let hover_bgra: Vec<u8> = strip_bgra.iter().map(|&v| ((v as f32 * 1.15).round().min(255.0)) as u8).collect();
    let (mask_hover, _) = scan::clean_chat_mask(&hover_bgra, sw, sh, 16.0);
    assert_eq!(mask_hover.iter().filter(|&&m| m).count(), 0);

    // 4. Синтетический белый чат с серым AA `[186..222]`, розовый шёпот `[255,119,255]`, тёмно-красный `[165,50,50]` и 2-px чёрная обводка.
    let mut chat_bgra = strip_bgra.clone();
    let paint = |buf: &mut [u8], x: usize, y: usize, rgb: [u8; 3]| {
        if x < sw && y < sh {
            let i = (y * sw + x) * 4;
            buf[i] = rgb[2];
            buf[i + 1] = rgb[1];
            buf[i + 2] = rgb[0];
        }
    };
    // Белый штрих [186,186,186] + [222,222,222] с 2-px чёрной обводкой на x=20..26, y=8..18 (далеко от текста).
    for y in 6..20 {
        for x in 18..28 {
            paint(&mut chat_bgra, x, y, [20, 20, 20]);
        }
    }
    for y in 8..18 {
        paint(&mut chat_bgra, 21, y, [186, 186, 186]);
        paint(&mut chat_bgra, 22, y, [222, 222, 222]);
        paint(&mut chat_bgra, 23, y, [250, 250, 250]);
        paint(&mut chat_bgra, 24, y, [186, 186, 186]);
    }
    // Розовый шёпот на x=60..64, тёмно-красный на x=90..94.
    for y in 8..18 {
        for x in 60..64 {
            paint(&mut chat_bgra, x, y, [255, 119, 255]);
        }
        for x in 90..94 {
            paint(&mut chat_bgra, x, y, [165, 50, 50]);
        }
    }
    let (mask_chat, _) = scan::clean_chat_mask(&chat_bgra, sw, sh, 16.0);
    // Все ядра чата и обводка в радиусе 2 px вычищены, а реальный текст в правой части (`(1)`) не тронут!
    assert!(mask_chat[12 * sw + 21] && mask_chat[12 * sw + 20] && mask_chat[12 * sw + 19]);
    assert!(mask_chat[12 * sw + 61] && mask_chat[12 * sw + 91]);
    let right_hit = (0..sh).any(|y| (sw - 40..sw).any(|x| mask_chat[y * sw + x]));
    assert!(!right_hit, "очистка чата не должна задевать незатронутое правое «(1)»");

    // 5. Водяной знак верхнего яруса (`book_one_row.png` y=69..104, x=260..489) отсекается как пустая полоса.
    let wm_rect = scan::StripRect { x0: 260, y0: 69, x1: 489, y1: 104 };
    assert!(scan::normalize_strip(&bgra, w, h, &wm_rect, 16.0).is_none());

    // 6. `compose_sheet` работает на 1080p, при сжатии `k < 1.0` (`max_dim = 400`), и `tail_crop` укладывается в `max_dim`.
    let sheet = scan::compose_sheet(&bgra, w, h, &layout, 2600).expect("sheet 1080p");
    assert_eq!(sheet.bands.len(), 1);
    assert!(sheet.gray.w <= 2600 && sheet.gray.h <= 2600 && sheet.bands[0].scale >= 1.5);
    let tiny = scan::compose_sheet(&bgra, w, h, &layout, 400).expect("sheet k<1");
    assert!(tiny.gray.w <= 400 && tiny.gray.h <= 400 && tiny.bands[0].scale < 1.0);
    let tc = scan::tail_crop(&sheet.strips[0], sheet.glyph_h, 2600).expect("tail crop");
    assert!(tc.w <= 2600 && tc.h <= 2600 && tc.w > 80);

    // 7. Синтетическая 1-ярусная карточка с 2-строчным переносом (56 px высотой) и квадратной рамкой руны слева.
    let (sw2, sh2) = (537usize, 690usize);
    let mut syn = vec![0u8; sw2 * sh2 * 4];
    for p in syn.chunks_exact_mut(4) {
        p.copy_from_slice(&[90, 110, 119, 255]); // фон страницы
    }
    let (cy0, cy1) = (100usize, 156usize); // 56 px = 1-ярусная карточка с 2 строками текста
    for y in cy0..cy1 {
        for x in 12..504 {
            let i = (y * sw2 + x) * 4;
            syn[i..i + 4].copy_from_slice(&[162, 180, 196, 255]);
        }
    }
    // Квадратная серая рамка руны 35x35 слева (x=18..53, y=104..139).
    for y in 104..139 {
        for x in [18usize, 19, 51, 52] {
            let i = (y * sw2 + x) * 4;
            syn[i..i + 4].copy_from_slice(&[65, 70, 75, 255]);
        }
    }
    // Две строки тёмного текста справа (x=250..490, реалистичная плотность штрихов ~25%).
    for y in (108..122).chain(132..146) {
        for x in 250..490 {
            if x % 4 == 0 {
                let i = (y * sw2 + x) * 4;
                syn[i..i + 4].copy_from_slice(&[15, 18, 20, 255]);
            }
        }
    }
    let lay2 = scan::segment_book(&syn, sw2, sh2, 1080, (1080.0 * 0.035) as usize);
    assert_eq!(lay2.rects.len(), 1);
    assert!(lay2.rects[0].x0 >= 53, "рамка руны должна быть отрезана даже при 2-строчном переносе: x0={}", lay2.rects[0].x0);
    assert!(lay2.rects[0].x0 <= 120 && lay2.rects[0].y1 - lay2.rects[0].y0 >= 48);
}

#[test]
fn book_v6_scrollbar_multires_and_merge() {
    // 1. Полоса прокрутки `bar` и `bar_near` на 4 разрешениях: 720p, 1080p, 1440p, 4K.
    let resize_rgba = |src_px: &[u8], sw: usize, sh: usize, nw: usize, nh: usize| -> Vec<u8> {
        let mut out = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            let sy = ((y as f32 + 0.5) * sh as f32 / nh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let (y0, y1, fy) = (sy.floor() as usize, (sy.floor() as usize + 1).min(sh - 1), sy - sy.floor());
            for x in 0..nw {
                let sx = ((x as f32 + 0.5) * sw as f32 / nw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
                let (x0, x1, fx) = (sx.floor() as usize, (sx.floor() as usize + 1).min(sw - 1), sx - sx.floor());
                for c in 0..4 {
                    let p00 = src_px[(y0 * sw + x0) * 4 + c] as f32;
                    let p10 = src_px[(y0 * sw + x1) * 4 + c] as f32;
                    let p01 = src_px[(y1 * sw + x0) * 4 + c] as f32;
                    let p11 = src_px[(y1 * sw + x1) * 4 + c] as f32;
                    let v = (p00 * (1.0 - fx) + p10 * fx) * (1.0 - fy) + (p01 * (1.0 - fx) + p11 * fx) * fy;
                    out[(y * nw + x) * 4 + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    };
    let bar_img = crate::png::decode(include_bytes!("shots/book_bar.png")).unwrap();
    let nobar_img = crate::png::decode(include_bytes!("shots/book_no_bar.png")).unwrap();

    for h in [720usize, 1080, 1440, 2160] {
        let w = h * 16 / 9;
        let sw = (bar_img.w as usize * h + 540) / 1080;
        let sh = (bar_img.h as usize * h + 540) / 1080;
        let x0 = h / 2; // 0.500 * H
        let card_right = (h as f32 * 0.502).round() as usize;

        for (img, want) in [(&bar_img, true), (&nobar_img, false)] {
            let scaled = resize_rgba(&img.px, img.w as usize, img.h as usize, sw, sh);
            let mut frame = vec![0u8; w * h * 4];
            for y in 0..sh.min(h) {
                for x in 0..sw.min(w - x0) {
                    let si = (y * sw + x) * 4;
                    let di = (y * w + x0 + x) * 4;
                    frame[di] = scaled[si + 2];
                    frame[di + 1] = scaled[si + 1];
                    frame[di + 2] = scaled[si];
                    frame[di + 3] = 255;
                }
            }
            assert_eq!(scan::bar(&frame, w, h), want, "bar() failed at {h}p want={want}");
            assert_eq!(scan::bar_near(&frame, w, h, card_right), want, "bar_near() failed at {h}p want={want}");
        }
    }

    // 2. Якорный `merge()`: краевые `vague()`, дубли при скролле вниз/вверх, `few`, `!bar`, симметрия `counted`, нераспознанное умение.
    let mk = |en: &str, name: &str, count: u32, counted: bool, unsure: bool| scan::Found {
        en: en.into(),
        name: name.into(),
        count,
        unsure,
        counted,
        x: 0.0,
        y: 0.0,
        h: 20.0,
    };
    let item = |en: &str, c: u32| mk(en, en, c, true, false);
    let vague = |s: &str| mk("", s, 1, false, false);
    let unk_skill = mk("", "Уровень умения 20: Ыыыыы ъъъъ", 1, false, false);
    assert!(!unk_skill.vague());

    let (d, e, a, b, c, f) = (item("Divine Orb", 1), item("Exalted Orb", 1), item("Chaos Orb", 1), item("Iron Rune", 1), item("Vaal Orb", 1), item("Perfect Flux", 1));

    // 1–2 нижние строки под чатом (`vague`) заменяются чистыми при прокрутке вниз без дублей.
    let m1 = scan::merge(vec![d.clone(), a.clone(), b.clone(), vague("фул з мусор")], vec![a.clone(), b.clone(), c.clone(), f.clone()], true);
    assert_eq!(m1, vec![d.clone(), a.clone(), b.clone(), c.clone(), f.clone()]);
    let m2 = scan::merge(vec![d.clone(), e.clone(), a.clone(), b.clone(), vague("чат 1"), vague("чат 2")], vec![a.clone(), b.clone(), c.clone(), f.clone()], true);
    assert_eq!(m2, vec![d.clone(), e.clone(), a.clone(), b.clone(), c.clone(), f.clone()]);

    // Верхняя краевая `vague` заменяется при прокрутке вверх.
    let m_up = scan::merge(vec![vague("верх мусор"), a.clone(), b.clone()], vec![d.clone(), e.clone(), a.clone(), b.clone()], true);
    assert_eq!(m_up, vec![d.clone(), e.clone(), a.clone(), b.clone()]);

    // Дубликаты на границе при скролле вниз и вверх.
    let dup_dn = scan::merge(vec![d.clone(), a.clone(), a.clone(), b.clone(), vague("мусор")], vec![a.clone(), b.clone(), c.clone(), e.clone()], true);
    assert_eq!(dup_dn, vec![d.clone(), a.clone(), a.clone(), b.clone(), c.clone(), e.clone()]);
    let dup_up = scan::merge(vec![a.clone(), b.clone(), c.clone()], vec![d.clone(), e.clone(), a.clone(), a.clone(), b.clone()], true);
    assert_eq!(dup_up, vec![d.clone(), e.clone(), a.clone(), a.clone(), b.clone(), c.clone()]);

    // Защита `few`: 2 разные книги с 1 общим предметом + хвостовой `vague` НЕ склеиваются.
    let diff = scan::merge(vec![c.clone(), b.clone(), a.clone(), vague("мусор")], vec![a.clone(), d.clone(), e.clone(), f.clone()], true);
    assert_eq!(diff, vec![a.clone(), d.clone(), e.clone(), f.clone()]);

    // Защита `!bar` (`whole`): старая 4-строчная книга не перетирает новую короткую 3-строчную с `vague`,
    // а та же самая 3-строчная книга на месте уточняется.
    let short_new = vec![a.clone(), b.clone(), vague("мусор")];
    assert_eq!(scan::merge(vec![a.clone(), b.clone(), c.clone(), d.clone()], short_new.clone(), false), short_new);
    assert_eq!(scan::merge(short_new, vec![a.clone(), b.clone(), f.clone()], false), vec![a.clone(), b.clone(), f.clone()]);

    // Симметрия ранга количества: и `merge(bad, good)`, и `merge(good, bad)` сохраняют `count = 3`.
    let good3 = item("Chaos Orb", 3);
    let bad1 = mk("Chaos Orb", "Chaos Orb", 1, false, true);
    assert_eq!(scan::merge(vec![good3.clone(), b.clone()], vec![bad1.clone(), b.clone()], true)[0].count, 3);
    assert_eq!(scan::merge(vec![bad1, b.clone()], vec![good3, b.clone()], true)[0].count, 3);

    // Нераспознанное умение не перетирается при слиянии.
    let kept_skill = scan::merge(vec![d.clone(), a.clone(), b.clone(), unk_skill.clone()], vec![a.clone(), b.clone(), c.clone(), f.clone()], true);
    assert_eq!(kept_skill, vec![a, b, c, f]);
}

mod waters_tests {
    use crate::pack::{Ns, Pack};
    use crate::price::Market;
    use crate::scan::Word;
    use crate::uniq::{Quotes, Sight};
    use crate::waters::{evaluate_verdict, find_card, localize_drop, parse_card, pick_beside_x, prepare_card, price, semi_global_ocr_distance, unpriced, MatchedIsland, Verdict, ISLANDS};
    use std::collections::HashSet;

    fn w(text: &str, x: f32, y: f32, h: f32) -> Word {
        Word { text: text.into(), x, y, w: text.chars().count() as f32 * 8.0, h }
    }

    #[test]
    fn dictionary_and_pack_drops_are_complete_and_valid() {
        let pack = Pack::load();
        assert_eq!(ISLANDS.len(), 20);
        let mut ids = HashSet::new();
        let mut ru_rumours = HashSet::new();
        let mut en_rumours = HashSet::new();
        let mut drop_count = 0usize;
        for isl in &ISLANDS {
            assert!(ids.insert(isl.id), "duplicate id {}", isl.id);
            assert!(ru_rumours.insert(isl.rumour_ru), "duplicate ru {}", isl.rumour_ru);
            assert!(en_rumours.insert(isl.rumour_en), "duplicate en {}", isl.rumour_en);
            for &en in isl.drops {
                drop_count += 1;
                let entry = pack.item(Ns::Item, en).or_else(|| pack.item(Ns::Unique, en)).or_else(|| pack.item(Ns::Gem, en));
                assert!(entry.is_some(), "drop key not found in pack.bin: {en}");
                let ru_name = localize_drop(&pack, en, true);
                assert!(!ru_name.is_empty() && ru_name != en, "missing RU localization for drop {en} -> {ru_name}");
            }
        }
        assert_eq!(drop_count, 29);
    }

    #[test]
    fn header_semi_global_dp_accepts_noisy_and_rejects_foreign() {
        let check = |s: &str| {
            let lines = vec![vec![w(s, 20.0, 20.0, 24.0)]];
            parse_card(&lines, 100.0, 120.0).header_ok
        };
        for ok in [
            "Неизведанные воды",
            "Неизведаные воды",
            "Слухи об острове",
            "Слухи об остра",
            "Слухи б острове г Е? S",
            "Uncharted Waters",
            "Island Rumours",
            "Island Rumors ! x",
            "Rumours of the Island",
        ] {
            assert!(check(ok), "expected header PASS for: {ok}");
        }
        for bad in [
            "",
            "Воды",
            "Неизведанные",
            "Поглощает: Журнал экспедиции",
            "Consumes: Expedition Logbook",
            "Рунотворческие комбинации",
            "Награды ритуала",
        ] {
            assert!(!check(bad), "expected header REJECT for: {bad}");
        }
        // Непосредственный sanity-check полуглобального DP на пустом/коротком входе.
        let anc = crate::scan::ocr_skeleton("Неизведанные воды");
        assert_eq!(semi_global_ocr_distance(&anc, &[]), anc.len() * 100);
    }

    #[test]
    fn two_stage_matching_handles_real_ocr_and_blocks_collisions() {
        // Все 20 RU + 20 EN чистых слухов матчатся однозначно на Ступени 1.
        for (i, isl) in ISLANDS.iter().enumerate() {
            for (hdr, rum, expect_ru) in [("Неизведанные воды", isl.rumour_ru, true), ("Uncharted Waters", isl.rumour_en, false)] {
                let lines = vec![vec![w(hdr, 20.0, 20.0, 24.0)], vec![w(rum, 20.0, 140.0, 24.0)]];
                let rep = parse_card(&lines, 100.0, 140.0);
                assert!(rep.header_ok, "header failed for {hdr}");
                assert_eq!(rep.matched_lines, 1, "failed on #{i} {rum}");
                assert_eq!(rep.stage1_lines, 1, "expected stage1 on #{i} {rum}");
                assert_eq!(rep.islands[0].idx, i, "wrong island on #{i} {rum}");
                assert_eq!(rep.russian, expect_ru, "wrong lang on #{i} {rum}");
            }
        }

        // Реальные искажения WinRT (RU + EN) и краевой фоллбек Ступени 2.
        let cases = [
            ("Неизведанные воды", "жо-жо нечистот", Some("Barren_Atoll")),
            ("Неизведанные воды", "Дикие бродяж на Те...", Some("Lush_Isle")),
            ("Неизведанные воды", "Дикие бродяж на Коле...", Some("Lush_Isle")),
            ("Неизведанные воды", "Последняя из паКших—", Some("Mournful_Cliffside")),
            ("Неизведанные воды", "Мрачна ц ужасна„.", Some("Bleached_Shoals")),
            ("Неизведанные воды", "Хотя 5ы сухо.„", Some("Sloughed_Gully")),
            ("Неизведанные воды", "нечисто...", Some("Barren_Atoll")),
            ("Неизведанные воды", "Мрачна", Some("Bleached_Shoals")),
            ("Неизведанные воды", "[ы сухо...", Some("Sloughed_Gully")),
            ("Uncharted Waters", "End of the clrcle...", Some("Sprawling_Jungle")),
            ("Uncharted Waters", "Nothing to drink...", Some("Stagnant_Basin")),
            ("Uncharted Waters", "Something fishy...", Some("Barren_Atoll")),
            // Опасные коллизии `#2 Упавшие звёзды` ↔ `#5 Пьющий звёзды` и ложные из pack.bin / чата:
            ("Неизведанные воды", "Пьущие звёзды...", None),
            ("Неизведанные воды", "Пьвшие звёзды...", None),
            ("Неизведанные воды", "Падающие звёзды...", None),
            ("Неизведанные воды", "звёзды", None),
            ("Неизведанные воды", "Отражающий посох", None),
            ("Uncharted Waters", "Window to Paradise", None),
            ("Неизведанные воды", "Рубин", None),
            ("Неизведанные воды", "Искра", None),
            ("Uncharted Waters", "atlas", None),
            ("Неизведанные воды", "Сульфит! куплю ваши выхи в чате", None), // obs.len() > cand.len() без паники
        ];
        for (hdr, rum, want) in cases {
            let lines = vec![vec![w(hdr, 20.0, 20.0, 24.0)], vec![w(rum, 20.0, 140.0, 24.0)]];
            let rep = parse_card(&lines, 100.0, 140.0);
            let got = rep.islands.first().map(|m| m.island().id);
            assert_eq!(got, want, "case {rum:?}: got {got:?}, want {want:?}");
        }
    }

    #[test]
    fn center_y_clustering_duplicates_and_stage1_tiebreak() {
        // Оторванная «Ч» (x=30, y=142) чуть ниже «то-то нечисто...» (x=55, y=140) должна склеиться ПЕРЕД ней;
        // а 3 близких строки слухов (pitch=38px, h=26px) НЕ должны слиться между собой.
        let lines = vec![
            vec![w("Неизведанные воды", 40.0, 20.0, 24.0)],
            vec![w("то-то нечисто...", 55.0, 140.0, 26.0)],
            vec![w("Ч", 30.0, 142.0, 22.0)],
            vec![w("Холодна как лёд...", 40.0, 178.0, 26.0)],
            vec![w("Холодна как лёд...", 40.0, 216.0, 26.0)],
        ];
        let rep = parse_card(&lines, 100.0, 150.0);
        assert!(rep.header_ok);
        assert_eq!(rep.rumour_lines, 3);
        assert_eq!(rep.matched_lines, 3);
        assert_eq!(rep.stage1_lines, 3);
        assert_eq!(rep.islands.len(), 2);
        assert_eq!(rep.islands[0].island().id, "Frigid_Bluffs");
        assert_eq!(rep.islands[0].count, 2);
        assert_eq!(rep.islands[1].island().id, "Barren_Atoll");
        assert_eq!(rep.islands[1].count, 1);
        assert_eq!(rep.matched_lines, rep.islands.iter().map(|m| m.count as usize).sum::<usize>());

        // Тай-брейк 2-го языка: полная строка Stage 1 (d=40) строго лучше обрезанного Stage 2 (d=0)!
        let pass_s2 = parse_card(&[vec![w("Неизведанные воды", 20.0, 20.0, 24.0)], vec![w("Мрачна", 20.0, 140.0, 24.0)]], 100.0, 140.0);
        let pass_s1 = parse_card(&[vec![w("Неизведанные воды", 20.0, 20.0, 24.0)], vec![w("Мрачна ц ужасна", 20.0, 140.0, 24.0)]], 100.0, 140.0);
        assert_eq!(pass_s2.stage1_lines, 0);
        assert_eq!(pass_s1.stage1_lines, 1);
        assert!(pass_s1.score() > pass_s2.score());
    }

    #[test]
    fn verdict_is_exhaustive_and_strictly_monotonic() {
        let idx_of = |id: &str| ISLANDS.iter().position(|i| i.id == id).unwrap();
        let m = |id: &str, count: u8| MatchedIsland { idx: idx_of(id), count, matched_ru: true };

        // Ключевые крайние комбинации из Раунда 2:
        assert_eq!(evaluate_verdict(&[m("Untainted_Paradise", 2)]), Verdict::XpOnlyA);
        assert_eq!(evaluate_verdict(&[m("Untainted_Paradise", 1), m("Moment_of_Zen", 2)]), Verdict::XpAndBPlusA);
        assert_eq!(evaluate_verdict(&[m("Castaway", 3)]), Verdict::GoldB);
        assert_eq!(evaluate_verdict(&[m("Castaway", 1), m("Sloughed_Gully", 2)]), Verdict::Weak { has_gold: true });
        assert_eq!(evaluate_verdict(&[m("Moment_of_Zen", 1), m("Barren_Atoll", 2)]), Verdict::Average);
        assert_eq!(evaluate_verdict(&[m("Barren_Atoll", 3)]), Verdict::Average);
        assert_eq!(evaluate_verdict(&[m("Exhumed_Ruins", 1), m("Sloughed_Gully", 2)]), Verdict::TopS);
        assert_eq!(evaluate_verdict(&[m("Frigid_Bluffs", 2)]), Verdict::StrongA);

        // Полный перебор монотонности по классам лут-силы `C < B < B+ < A_loot < S`.
        let rank = |v: Verdict| match v {
            Verdict::Unreadable => 0,
            Verdict::Weak { .. } => 1,
            Verdict::GoldB | Verdict::Average => 2,
            Verdict::XpOnlyA => 3,
            Verdict::XpAndBPlusA => 4,
            Verdict::GoodA => 5,
            Verdict::StrongA => 6,
            Verdict::TopS => 7,
        };
        let ladder = [
            idx_of("Sloughed_Gully"),  // 0: C
            idx_of("Barren_Atoll"),    // 1: B
            idx_of("Moment_of_Zen"),   // 2: B+
            idx_of("Frigid_Bluffs"),   // 3: A_loot
            idx_of("Obscure_Island"),  // 4: S
        ];
        let eval = |combo: &[usize]| -> u8 {
            let mut v: Vec<MatchedIsland> = vec![];
            for &id in combo {
                if let Some(s) = v.iter_mut().find(|x| x.idx == id) {
                    s.count += 1;
                } else {
                    v.push(MatchedIsland { idx: id, count: 1, matched_ru: true });
                }
            }
            rank(evaluate_verdict(&v))
        };
        for a in 0..ladder.len() {
            for b in 0..ladder.len() {
                for c in 0..ladder.len() {
                    let base = eval(&[ladder[a], ladder[b], ladder[c]]);
                    if a + 1 < ladder.len() {
                        assert!(eval(&[ladder[a + 1], ladder[b], ladder[c]]) >= base);
                    }
                    if b + 1 < ladder.len() {
                        assert!(eval(&[ladder[a], ladder[b + 1], ladder[c]]) >= base);
                    }
                    if c + 1 < ladder.len() {
                        assert!(eval(&[ladder[a], ladder[b], ladder[c + 1]]) >= base);
                    }
                }
            }
        }
    }

    #[test]
    fn pricing_resolver_unpriced_guard_and_unsold_filter() {
        let pack = Pack::load();
        let lines = vec![
            vec![w("Неизведанные воды", 20.0, 20.0, 24.0)],
            vec![w("Исток падения...", 20.0, 140.0, 24.0)],
            vec![w("Обезумевший вождь...", 20.0, 180.0, 24.0)],
        ];
        let rep = parse_card(&lines, 100.0, 140.0);
        assert_eq!(rep.islands.len(), 2);

        // 1. При пустом `Market` (`market.len() == 0`) `unpriced()` просит только `Ns::Unique`, но НЕ флудит `Ns::Gem`.
        let empty_m = Market::default();
        let mut q = Quotes::default();
        let want0 = unpriced(&pack, &empty_m, &q, "L", 1000, &rep);
        assert_eq!(want0, vec!["Olroth's Resolve".to_string()]);

        // 2. Когда `Market` загружен, но `Rakiata's Flow` отсутствует на бирже, `unpriced()` добавляет `"Rakiata's Flow (Support)"`.
        let market = Market::from_site(br#"{"league":"L","latest_epoch":900,"items":[
            {"name":"Divine Orb","price_ex":300},
            {"name":"Expedition Logbook","price_ex":45},
            {"name":"Shattered Triskelion","price_ex":120},
            {"name":"Olroth's Crest of the Sun","price_ex":250},
            {"name":"Olroth's Saga","price_ex":30},
            {"name":"Olroth's Conviction","price_ex":90},
            {"name":"Olroth's Hubris","price_ex":15}
        ]}"#).unwrap();
        let want1 = unpriced(&pack, &market, &q, "L", 1000, &rep);
        assert!(want1.contains(&"Olroth's Resolve".to_string()));
        assert!(want1.contains(&"Rakiata's Flow (Support)".to_string()));

        // 3. Непродаваемый `Olroth's Resolve` (`low == 0.0`) НЕ отображается как `~0 ex` и НЕ запрашивается повторно.
        q.learn("L", &Sight { name: "Olroth's Resolve".into(), price: 0.0, rolled: false, clean: false }, 1000);
        q.learn("L", &Sight { name: "Rakiata's Flow (Support)".into(), price: 600.0, rolled: false, clean: false }, 1000);
        assert!(unpriced(&pack, &market, &q, "L", 1000, &rep).is_empty());

        let priced = price(&pack, &market, &q, "L", 1000, rep);
        assert_eq!(priced.logbook_ex, Some(45.0));
        // Олрот: топ-3 по убыванию цены (250, 120, 90), непродаваемый `0.0` отфильтрован!
        let olroth = &priced.islands[0];
        assert_eq!(olroth.drops.len(), 3);
        assert_eq!(olroth.drops.iter().map(|d| d.en).collect::<Vec<_>>(), vec!["Olroth's Crest of the Sun", "Shattered Triskelion", "Olroth's Conviction"]);
        // Маноки: `Rakiata's Flow` взят из `Quotes` по ключу `"Rakiata's Flow (Support)"` и переведён на RU.
        let jade = &priced.islands[1];
        assert_eq!(jade.drops.len(), 1);
        assert_eq!(jade.drops[0].ex, 600.0);
        assert!(jade.drops[0].lots);
        assert_ne!(jade.drops[0].name, "Rakiata's Flow");
    }

    #[test]
    fn find_card_adaptive_brightness_and_zero_book_false_positives() {
        // Рисуем синтетическую карточку «Неизведанные воды» (0.283H × 0.181H) на тёмном Атласе 1920×1080.
        let (w, h) = (1920usize, 1080usize);
        let px0 = 800usize;
        let py0 = 320usize;
        let pw = 306usize; // 0.283 * 1080
        let ph = 196usize; // 0.181 * 1080

        for scale in [0.50f32, 1.0, 1.50] {
            let mut bgra = vec![0u8; w * h * 4];
            // Тёмно-синий океан Атласа
            for p in bgra.chunks_exact_mut(4) {
                p[0] = (28.0 * scale).min(255.0) as u8;
                p[1] = (24.0 * scale).min(255.0) as u8;
                p[2] = (14.0 * scale).min(255.0) as u8;
                p[3] = 255;
            }
            // Тёмная рамка карточки вокруг пергамента
            let fx0 = px0 - 24;
            let fy0 = py0 - 65;
            let fx1 = px0 + pw + 24;
            let fy1 = py0 + ph + 90;
            for y in fy0..fy1 {
                for x in fx0..fx1 {
                    let i = (y * w + x) * 4;
                    bgra[i] = (18.0 * scale).min(255.0) as u8;
                    bgra[i + 1] = (18.0 * scale).min(255.0) as u8;
                    bgra[i + 2] = (20.0 * scale).min(255.0) as u8;
                }
            }
            // Тёплый пергамент + голубовато-серая плашка + тёмные чернила слухов
            for y in py0..py0 + ph {
                let rel_y = (y - py0) as f32 / ph as f32;
                for x in px0..px0 + pw {
                    let i = (y * w + x) * 4;
                    let (r, g, b) = if (0.21..0.40).contains(&rel_y) && x > px0 + 60 && x < px0 + pw - 60 {
                        (129.0, 139.0, 132.0)
                    } else if (0.50..0.58).contains(&rel_y) && (x % 9) < 3 && x > px0 + 50 && x < px0 + pw - 50 {
                        (20.0, 18.0, 16.0) // чёрные чернила
                    } else {
                        let shade = if rel_y > 0.78 { 0.80 } else { 1.0 };
                        (165.0 * shade, 158.0 * shade, 144.0 * shade)
                    };
                    bgra[i] = (b * scale).min(255.0) as u8;
                    bgra[i + 1] = (g * scale).min(255.0) as u8;
                    bgra[i + 2] = (r * scale).min(255.0) as u8;
                }
            }

            // Курсор на иконке кораблика ниже карточки, на шапке и в центре карточки:
            for at in [(px0 as f32 + pw as f32 * 0.5, py0 as f32 + ph as f32 + 165.0), (px0 as f32 + pw as f32 * 0.5, py0 as f32 - 30.0)] {
                let found = find_card(&bgra, w, h, at).unwrap_or_else(|| panic!("find_card missed at scale={scale} at={at:?}"));
                assert!((found.parchment.x0 as isize - px0 as isize).abs() <= 8);
                assert!((found.parchment.y0 as isize - py0 as isize).abs() <= 8);
                assert!((found.parchment.w() as isize - pw as isize).abs() <= 12);
                assert!((found.parchment.h() as isize - ph as isize).abs() <= 12);
                let sheet = prepare_card(&bgra, w, h, &found, 2600).expect("prepare_card failed");
                assert!(sheet.gray.w <= 2600 && sheet.gray.h <= 2600);
                assert!(sheet.rumours_y0 > 0.0 && sheet.rumours_y0 < sheet.gray.h as f32);
            }
            // В пустом океане вдали от карточки — строго None.
            assert!(find_card(&bgra, w, h, (200.0, 900.0)).is_none());
        }

        // 0 ложных срабатываний на реальных скриншотах книги экспедиции `src/shots/book_*.png`.
        for raw in [
            include_bytes!("shots/book_one_row.png").as_slice(),
            include_bytes!("shots/book_bar.png").as_slice(),
            include_bytes!("shots/book_no_bar.png").as_slice(),
        ] {
            let img = crate::png::decode(raw).unwrap();
            let (bw, bh) = (img.w, img.h);
            let mut bgra = vec![0u8; bw * bh * 4];
            for (src, dst) in img.px.chunks_exact(4).zip(bgra.chunks_exact_mut(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
            assert!(find_card(&bgra, bw, bh, (bw as f32 * 0.5, bh as f32 * 0.5)).is_none(), "false positive on book shot {bw}x{bh}");
        }
    }

    #[test]
    fn beside_card_flips_left_and_handles_negative_secondary_monitor() {
        // Помещается справа (1920×1080): ставим справа от карточки.
        assert_eq!(pick_beside_x(600, 950, 24, 428, 0, 1920), 974);
        // У правого края (1500..1850): справа не влезает (1874+428 > 1920) → флип влево!
        assert_eq!(pick_beside_x(1500, 1850, 24, 428, 0, 1920), 1048);
        // Вторичный монитор слева (`scr = [-1920..0]`): карточка у правого края левого монитора (-420..-70) → флип влево внутри [-1920..0].
        assert_eq!(pick_beside_x(-420, -70, 24, 428, -1920, 0), -872);
        // Карточка слева на левом мониторе (-1800..-1450) → ставим справа внутри [-1920..0].
        assert_eq!(pick_beside_x(-1800, -1450, 24, 428, -1920, 0), -1426);
        // Очень узкий экран (700 px), карточка в центре (200..550) → справа 126 px, слева 176 px → выбираем левую сторону.
        assert_eq!(pick_beside_x(200, 550, 24, 428, 0, 700), -252);
    }
}

#[test]
fn book_skill_ranges_random_currency_uncut_and_special_rewards() {
    use crate::uniq::{gem, unpriced_book, Quote};
    let pack = Pack::load();
    let market = Market::from_site(br#"{"league":"L","latest_epoch":1,"items":[
        {"name":"Divine Orb","price_ex":300},
        {"name":"Exalted Orb","price_ex":1},
        {"name":"Chaos Orb","price_ex":12},
        {"name":"Orb of Alchemy","price_ex":0.2},
        {"name":"Uncut Skill Gem (Level 5)","price_ex":0.5},
        {"name":"Uncut Skill Gem (Level 20)","price_ex":90},
        {"name":"Thaumaturgic Flux (Level 6)","price_ex":0.4}
    ]}"#).unwrap();
    let names = Names::new(&pack, &market);

    let rows = [
        "Уровень умения 20: Реликты Калгуура",
        "Умение: Реликты Калгуура",
        "Умение: Веризиевые проявления",
        "Skill: Grim Pillars",
        "5 шт. случайной валюты",
        "5x Random Currency",
        "Неогранённый камень умения",
        "Дар Олроту",
        "Ключ к Бухте Криллсона",
        "Чародейский расплав (Уровень 6)",
    ];
    let found = scan::items(&names, &rows.iter().enumerate().map(|(i, s)| line(s, 0.0, i as f32 * 50.0)).collect::<Vec<_>>(), 0.0..900.0);
    assert_eq!(found.len(), rows.len(), "{found:#?}");
    assert_eq!(found[0].en, "Remnants of Kalguur (Level 20)");
    assert_eq!(found[1].en, "Remnants of Kalguur (Skill)");
    assert_eq!(found[2].en, "Verisium Manifestations (Skill)");
    assert_eq!(found[3].en, "Grim Pillars (Skill)");
    assert_eq!((found[4].en.as_str(), found[4].count), (scan::RANDOM_CURRENCY, 5));
    assert_eq!((found[5].en.as_str(), found[5].count), (scan::RANDOM_CURRENCY, 5));
    assert_eq!(found[6].en, "Uncut Skill Gem");
    assert_eq!(found[7].en, "Olroth's Boon");
    assert_eq!(found[8].en, "Krillson's Bay Key");
    assert_eq!(found[9].en, "Thaumaturgic Flux (Level 6)");

    // `uniq::gem` поддерживает `(Skill)` без регрессии.
    assert_eq!(gem("Remnants of Kalguur (Skill)"), Some(("Remnants of Kalguur", None)));

    // Умение 1: известна только `(Level 20)` -> `до 45.8 ex` + запрос `(Skill)` в `unpriced_book`.
    // Умение 2: известны обе границы -> диапазон `1 – 5 ex`, `unpriced_book` не просит.
    // Умение 3: не известно ничего -> `unpriced_book` просит и `(Skill)`, и `(Level 20)`.
    let priced = scan::price(&market, &found, |n| match n {
        "Remnants of Kalguur (Level 20)" => Some(Quote { low: 45.8, high: 45.8, ..Default::default() }),
        "Verisium Manifestations (Skill)" => Some(Quote { low: 1.0, high: 1.0, ..Default::default() }),
        "Verisium Manifestations (Level 20)" => Some(Quote { low: 5.0, high: 5.0, ..Default::default() }),
        _ => None,
    });

    // `Умение: Реликты Калгуура`: верхняя граница 45.8 сразу видна, нижняя ждёт «Найти цены».
    assert_eq!((priced[1].each, priced[1].high, priced[1].need_low, priced[1].need_high), (None, Some(45.8), true, false));
    // `Умение: Веризиевые проявления`: полный диапазон 1..5 ex.
    assert_eq!((priced[2].each, priced[2].high, priced[2].need_low, priced[2].need_high), (Some(1.0), Some(5.0), false, false));
    // `5 шт. случайной валюты`: диапазон 5×0.2..5×300 = 1..1500 ex, НЕ перебивает `best()`!
    assert_eq!((priced[4].total(), priced[4].total_high()), (Some(1.0), Some(1500.0)));
    // `Неогранённый камень умения` (без уровня): диапазон по бирже 0.5..90 ex, пометка «ур. 5–20».
    assert_eq!((priced[6].total(), priced[6].total_high(), priced[6].note.as_deref()), (Some(0.5), Some(90.0), Some("ур. 5–20")));
    // Особые награды без цены на бирже.
    assert!(priced[7].special && priced[8].special);
    // `Чародейский расплав (Уровень 6)` с ценой с биржи.
    assert_eq!(priced[9].total(), Some(0.4));

    // `best()` выбирает гарантированную `Уровень умения 20: Реликты Калгуура` (45.8 ex), а НЕ случайную валюту!
    assert_eq!(scan::best(&priced), Some(0));

    // `unpriced_book` запрашивает недостающие ключи для `(Skill)` и `(Level 20)`, не трогая особые награды/случайную валюту.
    assert_eq!(
        unpriced_book(&pack, &priced),
        vec![
            "Grim Pillars (Level 20)".to_string(),
            "Grim Pillars (Skill)".to_string(),
            "Remnants of Kalguur (Skill)".to_string(),
        ]
    );

    // Плашки `tags::book`: диапазон `1–5` и `до 46` отображаются корректно.
    let tags = crate::tags::book(&priced, &market, scan::best(&priced).and_then(|i| priced[i].total()), (0.0, 0.0, 500.0));
    let labels: Vec<String> = tags.iter().map(|t| t.lines[0].0.clone()).collect();
    assert!(labels.contains(&"до 46".to_string()), "{labels:?}");
    assert!(labels.contains(&"1–5".to_string()), "{labels:?}");
}

// =========================================================================
// Мгновенная примерная оценка путевых камней (карт) — src/maps.rs
// =========================================================================

fn golden_map_p2map2(when: u64) -> String {
    format!(
        "P2MAP2\n\
M\tL\t{when}\t300\n\
F\tL\t50,30,45,25,115\t1.2\n\
G\tL\t20,14,20,14,95\t1,0.45,1.05,1.15,0.3\t1.2\t0.55\n\
A\tL\t14\trare\t1\t0\t{when}\t1\t0.9\t1.2\t15\t500\n\
A\tL\t15\tnormal\t1\t0\t{when}\t17\t15.9\t17.6\t10\t844\n\
A\tL\t15\tmagic\t1\t0\t{when}\t8\t6.9\t8\t10\t9526\n\
A\tL\t15\trare\t1\t0\t{when}\t5\t4\t6\t15\t10000\n\
A\tL\t15\trare\t1\t1\t{when}\t4\t3\t5\t15\t10000\n\
A\tL\t15\trare\t0\t0\t{when}\t2\t1.8\t2.4\t12\t2000\n\
A\tL\t15\trare\t0\t1\t{when}\t3\t2.5\t3.6\t12\t3000\n\
A\tL\t16\trare\t1\t1\t{when}\t160\t130\t190\t15\t10000\n\
A\tL\t16\trare\t0\t1\t{when}\t700\t550\t850\t12\t30\n"
    )
}

fn fake_map_item(pack: &Pack, tier: u8, rarity: Rarity, unid: bool, corrupted: bool, stats: [f32; 5]) -> crate::parse::Item {
    let mut it = crate::parse::parse(
        pack,
        &format!("Item Class: Waystones\nRarity: Rare\nTest\nWaystone (Tier {tier})\n--------\nItem Level: 81\n"),
    )
    .unwrap();
    it.rarity = rarity;
    it.unidentified = unid;
    it.corrupted = corrupted;
    it.map = stats;
    it
}

#[test]
fn maps_tier_of_real_samples() {
    let pack = Pack::load();
    for (text, want) in [
        ("Класс предмета: Путевые камни\nРедкость: Редкий\nТест\nПутевой камень (Ур. 14)\n--------\nУровень монстров: 78\n", Some(14)),
        ("Item Class: Waystones\nRarity: Normal\nWaystone (Tier 15)\n--------\nMonster Level: 79\n", Some(15)),
        ("Класс предмета: Путевые камни\nРедкость: Волшебный\nПутевой камень (Ур. 15)\n--------\nУровень монстров: 79\n", Some(15)),
        ("Item Class: Waystones\nRarity: Rare\nBlasted Control\nWaystone (Tier 16)\n--------\nMonster Level: 80\n--------\nCorrupted\n", Some(16)),
        ("Класс предмета: Путевые камни\nРедкость: Редкий\nПутевой камень (Ур. 15)\n--------\nНеопознано\n", Some(15)),
    ] {
        let it = parse(&pack, text).unwrap();
        assert_eq!(it.map_tier, 0, "real samples omit Waystone Tier property");
        assert_eq!(crate::maps::tier_of(&it), want, "{text}");
    }
}

#[test]
fn maps_p2map2_roundtrip_and_rejects_p2map1() {
    let now = 1_800_000_000u64;
    // Старый заголовок P2MAP1 должен полностью игнорироваться
    assert_eq!(crate::maps::Store::load("P2MAP1\nM\tL\t1800000000\t300\n").len(), 0);

    let raw = format!(
        "{}\
A\tM2\t15\trare\t1\t0\t{}\t2\t1.8\t2.5\t10\t100\n\
A\tBAD\t15\trare\t1\t0\t{}\tNaN\t1\t2\t10\t100\n",
        golden_map_p2map2(now - 3600),
        now + 500, // часы клиента отстают — saturating_sub не ломает свежесть
        now - 100
    );
    let st = crate::maps::Store::load(&raw);
    assert_eq!(st.len(), 2);
    assert_eq!(st.get("L").unwrap().anchors.len(), 9);
    assert_eq!(st.get("L").unwrap().floor_caps, [50.0, 30.0, 45.0, 25.0, 115.0]);
    assert_eq!(st.get("L").unwrap().floor_base, [20.0, 14.0, 20.0, 14.0, 95.0]);
    assert!((st.get("L").unwrap().load_cap - 1.2).abs() < 1e-4);
    assert!((st.get("L").unwrap().load_cap_t16 - 0.55).abs() < 1e-4);
    assert!(st.get("BAD").is_none());

    let saved = st.save();
    let again = crate::maps::Store::load(&saved);
    assert_eq!(st, again);

    let mut dst = crate::maps::Store::default();
    assert_eq!(dst.merge(again.clone(), now), 2);
    assert_eq!(dst.merge(again, now + crate::maps::EXPIRE + 1000), 0);
    assert_eq!(dst.len(), 0);
}

#[test]
fn maps_honest_hybrid_floors_and_live_fallback() {
    let pack = Pack::load();
    let now = 1_800_000_000u64;
    let st = crate::maps::Store::load(&golden_map_p2map2(now - 3600));

    // Карта игрока (42/6/66/13/125 за 2 div) -> строго None (сразу живой поиск!)
    let user_map = fake_map_item(&pack, 15, Rarity::Rare, false, true, [42.0, 6.0, 66.0, 13.0, 125.0]);
    assert!(crate::maps::estimate_map(&st, "L", &user_map, 360.0, now).is_none());

    // Синергичные дорогие комбинации -> строго None (живой поиск!)
    for juiced in [
        [60.0, 0.0, 0.0, 0.0, 90.0],     // iir > 50
        [0.0, 35.0, 0.0, 0.0, 90.0],     // pack > 30
        [0.0, 0.0, 50.0, 0.0, 90.0],     // rare > 45
        [0.0, 0.0, 0.0, 30.0, 90.0],     // eff > 25
        [0.0, 0.0, 0.0, 0.0, 125.0],     // bonus > 115
        [45.0, 0.0, 40.0, 0.0, 100.0],   // iir+rare (17-30 ex)
        [40.0, 0.0, 0.0, 20.0, 80.0],    // iir+eff (17 ex)
        [0.0, 0.0, 35.0, 20.0, 80.0],    // rare+eff (31 ex)
        [45.0, 25.0, 35.0, 0.0, 100.0],  // 3-stat 2 div
    ] {
        assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, false, false, juiced), 300.0, now).is_none(), "{juiced:?}");
    }

    // Все статы 0 на опознанной редкой (защита от сбоя парсинга) -> None
    let zero = fake_map_item(&pack, 15, Rarity::Rare, false, false, [0.0; 5]);
    assert!(crate::maps::estimate_map(&st, "L", &zero, 300.0, now).is_none());

    // Реальные мусорные 6-модовые T15 (1–5 ex) -> мгновенная оценка пола!
    let user_1ex = fake_map_item(&pack, 15, Rarity::Rare, false, false, [37.0, 16.0, 18.0, 0.0, 100.0]);
    let e_cln = crate::maps::estimate_map(&st, "L", &user_1ex, 300.0, now).unwrap();
    assert!((e_cln.ex - 5.0).abs() < 1e-3 && e_cln.trust == 3 && !e_cln.ceiling);
    let e_cor = crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, false, true, [28.0, 9.0, 18.0, 13.0, 70.0]), 300.0, now).unwrap();
    assert!((e_cor.ex - 4.0).abs() < 1e-3 && e_cor.trust == 3);
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, false, false, [41.0, 15.0, 0.0, 13.0, 100.0]), 300.0, now).is_some());

    // T16: corrupted=true оценивается только для слабого пола (load <= 0.55), хорошая T16 -> None, corrupted=false -> None
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 16, Rarity::Rare, false, true, [28.0, 9.0, 18.0, 13.0, 70.0]), 300.0, now).is_some());
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 16, Rarity::Rare, false, true, [38.0, 15.0, 28.0, 13.0, 100.0]), 300.0, now).is_none());
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 16, Rarity::Rare, false, false, [10.0, 0.0, 0.0, 0.0, 30.0]), 300.0, now).is_none());
    // T14: clean оценивается, corrupted rare / magic / normal -> ceiling ≤ T14
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 14, Rarity::Rare, false, false, [10.0, 0.0, 0.0, 0.0, 0.0]), 300.0, now).is_some());
    let e14_cor = crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 14, Rarity::Rare, false, true, [28.0, 9.0, 18.0, 13.0, 70.0]), 300.0, now).unwrap();
    assert!(e14_cor.ceiling && (e14_cor.ex - 1.0).abs() < 1e-3);
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 14, Rarity::Magic, false, false, [0.0; 5]), 300.0, now).unwrap().ceiling);

    // T1..T13: и чистая, и осквернённая (без Delirious/Abyss/mirrored) -> ceiling (trust = 2); устаревшая -> None
    let e10 = crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 10, Rarity::Rare, false, false, [0.0; 5]), 300.0, now).unwrap();
    assert!(e10.ceiling && e10.trust == 2 && (e10.ex - 1.0).abs() < 1e-3);
    let e10_cor = crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 10, Rarity::Rare, false, true, [0.0; 5]), 300.0, now).unwrap();
    assert!(e10_cor.ceiling && e10_cor.trust == 2);
    let st_old = crate::maps::Store::load(&golden_map_p2map2(now - 20 * 3600));
    assert!(crate::maps::estimate_map(&st_old, "L", &fake_map_item(&pack, 10, Rarity::Rare, false, false, [0.0; 5]), 300.0, now).is_none());

    // Enchant / Desecrated / unrevealed / mirrored / sanctified -> None на ВСЕХ тирах включая T10 и T15 unid
    for tier in [10u8, 15] {
        let mut ench = fake_map_item(&pack, tier, Rarity::Rare, tier == 15, false, [0.0; 5]);
        ench.lines.push(crate::parse::Line { text: "30% Delirious".into(), kind: Kind::Enchant, tier: None, suffix: None, mod_id: 0, found: None });
        assert!(crate::maps::estimate_map(&st, "L", &ench, 300.0, now).is_none());
        let mut unrev = fake_map_item(&pack, tier, Rarity::Rare, tier == 15, false, [0.0; 5]);
        unrev.unrevealed = 1;
        assert!(crate::maps::estimate_map(&st, "L", &unrev, 300.0, now).is_none());
        let mut mir = fake_map_item(&pack, tier, Rarity::Rare, tier == 15, false, [0.0; 5]);
        mir.mirrored = true;
        assert!(crate::maps::estimate_map(&st, "L", &mir, 300.0, now).is_none());
        let mut sanc = fake_map_item(&pack, tier, Rarity::Rare, tier == 15, false, [0.0; 5]);
        sanc.sanctified = true;
        assert!(crate::maps::estimate_map(&st, "L", &sanc, 300.0, now).is_none());
    }

    // Normal / Magic clean T15 -> собственные якоря; corrupted T15 Magic -> ceiling ≤ T15 rare cor
    assert!((crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Normal, false, false, [0.0; 5]), 300.0, now).unwrap().ex - 17.0).abs() < 1e-3);
    let e15m_cor = crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Magic, false, true, [0.0; 5]), 300.0, now).unwrap();
    assert!(e15m_cor.ceiling && (e15m_cor.ex - 4.0).abs() < 1e-3);

    // Unidentified T15 clean vs corrupted, T16 corrupted vs clean
    assert!((crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, true, false, [0.0; 5]), 300.0, now).unwrap().ex - 2.0).abs() < 1e-3);
    assert!((crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, true, true, [0.0; 5]), 300.0, now).unwrap().ex - 3.0).abs() < 1e-3);
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 16, Rarity::Rare, true, true, [0.0; 5]), 300.0, now).is_some());
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 16, Rarity::Rare, true, false, [0.0; 5]), 300.0, now).is_none());
    // Дрейф курса div > 35% -> trust = 1 -> None
    assert!(crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Rare, true, false, [0.0; 5]), 450.0, now).is_none());
    // Fallback divine при live_divine == 0
    assert!((crate::maps::estimate_map(&st, "L", &fake_map_item(&pack, 15, Rarity::Normal, false, false, [0.0; 5]), 0.0, now).unwrap().divine - 300.0).abs() < 1e-3);
}

#[test]
fn stage3_tablet_uses_helper_p5_and_crowd_queue() {
    use crate::crowd::{clean_slice, Domain, ObsEntry, ObsItem, ObserveQueue, QUEUE_MAX};
    use crate::helper::{build_trade_query, extract_lots, validate_task, FilterSpec, HelperState, StepSpec, TaskSpec, PROTO};
    use std::time::{Duration, Instant};

    let pack = Pack::load();
    assert_eq!(PROTO, 2);

    // 1. tablet_uses EN/RU + Precursor Tablet alias
    assert_eq!(crate::parse::parse_tablet_uses("17 uses remaining"), Some((17, None)));
    assert_eq!(crate::parse::parse_tablet_uses("Uses remaining: 10/12"), Some((10, Some(12))));
    assert_eq!(crate::parse::parse_tablet_uses("Осталось применений: 8"), Some((8, None)));
    assert_eq!(crate::parse::parse_tablet_uses("Осталось зарядов - 10"), Some((10, None)));
    assert_eq!(crate::parse::parse_tablet_uses("10 uses remaining"), Some((10, None)));
    let now = 1_760_000_000u64;
    let ru_tab = parse(&pack, "Класс предмета: Плитки\nРедкость: Редкий\nПотусторонний ордер\nЗаражённая плитка\n--------\nУровень предмета: 80\n--------\n{ Собственное свойство }\nДобавляет Заражение на карту\nОсталось зарядов - 10\n").unwrap();
    assert_eq!(ru_tab.category, "TowerAugment");
    assert_eq!(ru_tab.base_en, "Irradiated Tablet");
    assert_eq!(ru_tab.tablet_uses, Some(10));
    assert!(!ru_tab.corrupted);
    let ru_plan = plan(&pack, &ru_tab, 0.1, None);
    let mut t_found = crate::trade::Found::default();
    t_found.total = 20;
    t_found.list = (0..6).map(|i| Listing {
        amount: 5.0 + i as f32, currency: "exalted".into(), ex: Some(5.0 + i as f32),
        seller: format!("t{i}"), indexed: now - 3600, ..Default::default()
    }).collect();
    // Плитка без явного фильтра corrupted в query всё равно принимается observe_from_search
    // и фильтрует лоты строго по l.item.corrupted == it.corrupted!
    let t_obs = crate::crowd::observe_from_search("L", "L", "L", 346.0, &ru_plan, &ru_tab, &Shop::default(), &t_found, None, now);
    assert!(t_obs.is_some());

    // Карта T15 без ручного фильтра corrupted в query тоже принимается observe_from_search
    // и отсеивает чужое состояние по l.item.corrupted == it.corrupted!
    let m15 = fake_map_item(&pack, 15, Rarity::Rare, false, false, [60.0, 0.0, 0.0, 0.0, 80.0]);
    let m_plan = plan(&pack, &m15, 0.1, None);
    let m_obs = crate::crowd::observe_from_search("L", "L", "L", 346.0, &m_plan, &m15, &Shop::default(), &t_found, None, now);
    assert!(m_obs.is_some());
    assert_eq!(m_obs.unwrap().domain, Domain::Map);
    let tab_text = samples(EN).into_iter().find(|(n, _)| *n == "TwoLineOneImplicitItem").unwrap().1;
    let tab = parse(&pack, tab_text).unwrap();
    assert_eq!(tab.category, "TowerAugment");
    assert_eq!(tab.base_en, "Delirium Tablet");
    assert_eq!(tab.tablet_uses, Some(17));

    // 2. HelperState p5_hits_unix 50% cap (18 at 300/6h -> cap=36; 36 at 600/6h -> cap=72)
    let mut hs = HelperState::default();
    for i in (0..17).rev() {
        hs.record_p5_hit(now - i * 10);
    }
    assert!(hs.can_allow_p5(36, now));
    hs.record_p5_hit(now);
    assert!(!hs.can_allow_p5(36, now));
    assert!(hs.can_allow_p5(72, now));
    hs.prune(now + 22_000);
    assert_eq!(hs.p5_hits_in_6h(now + 22_000), 0);

    // 3. P5 validation matrix & query builders
    let valid_stat = "explicit.stat_3299347043";
    let p5_sock = TaskSpec {
        lease_id: "lease-p5-1".into(),
        expires_in: 180,
        league: "L".into(),
        kind: "unique".into(),
        name: "p5u:p5_sock:base:Aurseize".into(),
        item_name: Some("Aurseize".into()),
        item_type: None,
        map_tier: None,
        rarity: None,
        steps: vec![StepSpec { slot: "p5_sock".into(), corrupted: Some(true), sockets_min: Some(2), ..Default::default() }],
    };
    assert!(validate_task(&pack, &p5_sock, "L", "L").is_ok());
    let q_sock: serde_json::Value = serde_json::from_str(&build_trade_query(&p5_sock, &p5_sock.steps[0])).unwrap();
    assert_eq!(q_sock["query"]["name"], "Aurseize");
    assert_eq!(q_sock["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"], 2);

    // T16 clean map MUST be rejected
    let p5_map_bad = TaskSpec {
        lease_id: "lease-p5-m".into(),
        expires_in: 180,
        league: "L".into(),
        kind: "map".into(),
        name: "p5m:t16_clean|55:0:0:0:0".into(),
        item_name: None,
        item_type: None,
        map_tier: Some(16),
        rarity: None,
        steps: vec![StepSpec { slot: "p5_map".into(), corrupted: Some(false), map_filters: Some([55, 0, 0, 0, 0]), ..Default::default() }],
    };
    assert!(validate_task(&pack, &p5_map_bad, "L", "L").is_err());

    // Tablet: uses_min=1 rejected; uses_min=2 + static bool mod without min/max accepted!
    let p5_tab_bool = TaskSpec {
        lease_id: "lease-p5-t".into(),
        expires_in: 180,
        league: "L".into(),
        kind: "tablet".into(),
        name: "p5t:s|Ritual Tablet|rare|0|explicit.stat_120737942|bool|t0".into(),
        item_name: None,
        item_type: Some("Ritual Tablet".into()),
        map_tier: None,
        rarity: Some("rare".into()),
        steps: vec![StepSpec {
            slot: "p5_tablet".into(),
            corrupted: Some(false),
            uses_min: Some(2),
            filters: vec![FilterSpec { id: "explicit.stat_120737942".into(), min: None, max: None }],
            count_min: 1,
            ..Default::default()
        }],
    };
    assert!(validate_task(&pack, &p5_tab_bool, "L", "L").is_ok());
    let mut p5_tab_used = p5_tab_bool.clone();
    p5_tab_used.steps[0].uses_min = Some(1);
    assert!(validate_task(&pack, &p5_tab_used, "L", "L").is_err());
    let mut p5_tab_nonbool = p5_tab_bool.clone();
    p5_tab_nonbool.steps[0].filters[0].id = valid_stat.into();
    assert!(validate_task(&pack, &p5_tab_nonbool, "L", "L").is_err());

    // 4. CompactLot fl bits 16 & 32
    let raw = vec![serde_json::json!({
        "listing": {"indexed": "2026-12-30T01:00:00Z", "account": {"name": "X"}, "price": {"amount": 5.0, "currency": "exalted"}},
        "item": {"identified": false, "desecratedMods": [{"description": "+10 life"}], "sockets": [{}]}
    })];
    let lots = extract_lots(&raw, "lease-1");
    assert_eq!(lots[0].fl & (16 | 32), 16 | 32);

    let raw_ident_missing = vec![serde_json::json!({
        "listing": {"indexed": "2026-12-30T01:00:00Z", "account": {"name": "Y"}, "price": {"amount": 5.0, "currency": "exalted"}},
        "item": {"sockets": [{}]}
    })];
    assert_eq!(extract_lots(&raw_ident_missing, "lease-1")[0].fl & 32, 0);

    // 5. crowd::clean_slice strips single sniper (< 0.25x)
    let inp = vec![
        Listing { ex: Some(1.0), seller: "s0".into(), ..Default::default() },
        Listing { ex: Some(20.0), seller: "s1".into(), ..Default::default() },
        Listing { ex: Some(21.0), seller: "s2".into(), ..Default::default() },
        Listing { ex: Some(22.0), seller: "s3".into(), ..Default::default() },
    ];
    let cleaned = clean_slice(inp, 360.0);
    assert_eq!(cleaned.len(), 3);
    assert_eq!(cleaned[0].seller, "s1");

    // 6. ObserveQueue dedup, cap <= 64, 403/429/5xx backoff, clear()
    let mut oq = ObserveQueue::new();
    let mk = |k: String| ObsEntry {
        domain: Domain::Map,
        league: "L".into(),
        bucket_key: k.clone(),
        client_div: 360.0,
        item: ObsItem::Tablet { bucket_key: k, price_ex: 2.0, sellers: 5, total: 12 },
    };
    assert!(oq.push(mk("k0".into())));
    assert!(!oq.push(mk("k0".into()))); // dedup!
    for i in 1..80 {
        oq.push(mk(format!("k{i}")));
    }
    assert_eq!(oq.len(), QUEUE_MAX);
    let t0 = Instant::now();
    assert!(oq.take_batch(t0).is_some());
    oq.on_result(Some(403), None, t0);
    assert!(oq.take_batch(t0 + Duration::from_secs(120)).is_none()); // 30m cooldown
    oq.clear();
    assert!(oq.is_empty());
}

#[test]
fn stage4_profiles_map_surface_and_tablet_surface() {
    let pack = Pack::load();
    let now = 1_760_000_000u64;

    // 1. P2UPROF1 roundtrip + 10-day TTL + cor_low / sock_low
    let raw_prof = format!(
        "P2UPROF1\nM\tL\t{now}\t360.000\nU\tL\tAurseize\t{now}\t20.000\t45.000\t80.000\t120.000\t18.000\t55.000\t3\texplicit.stat_100=0.72,explicit.stat_101=0.28\t31\n"
    );
    let ps = crate::uniq::Profiles::load(&raw_prof);
    let ps2 = crate::uniq::Profiles::load(&ps.save());
    assert_eq!(ps, ps2);
    assert!(ps.get("L", "Aurseize", now + 100).is_some());
    assert!(ps.get("L", "Aurseize", now + 11 * 86_400).is_none());
    let row = ps.get("L", "Aurseize", now).unwrap();
    assert_eq!(row.weights[0].0, "explicit.stat_100");
    assert!((row.weights[0].1 - 0.72).abs() < 1e-3);

    // 2. P2MSURF1 roundtrip + 5-axis proximity + FLOOR_CAPS + 24h TTL + spread <= 2.5
    let raw_ms = format!(
        "P2MSURF1\nM\tL\t{now}\t360.000\nB\tL\tt15_cor\t55,0,0,0,0\t{now}\t18.000\t14.000\t22.000\t3\n"
    );
    let ms = crate::maps::SurfaceStore::load(&raw_ms);
    let ms2 = crate::maps::SurfaceStore::load(&ms.save());
    assert_eq!(ms, ms2);
    let ok_map = fake_map_item(&pack, 15, Rarity::Rare, false, true, [60.0, 10.0, 10.0, 10.0, 90.0]);
    let est = crate::maps::estimate_map_surface(&ms, "L", &ok_map, 360.0, now + 3600).unwrap();
    assert!(est.from_surface && est.trust >= 2 && (est.ex - 18.0).abs() < 1e-2);
    // Inactive bonus > FLOOR_CAPS[4] (115) -> None
    let bad_bonus = fake_map_item(&pack, 15, Rarity::Rare, false, true, [60.0, 10.0, 10.0, 10.0, 120.0]);
    assert!(crate::maps::estimate_map_surface(&ms, "L", &bad_bonus, 360.0, now + 3600).is_none());
    // Stale >= 24h -> None
    assert!(crate::maps::estimate_map_surface(&ms, "L", &ok_map, 360.0, now + 25 * 3600).is_none());
    // Unrevealed -> None
    let mut unrev = ok_map.clone();
    unrev.unrevealed = 1;
    assert!(crate::maps::estimate_map_surface(&ms, "L", &unrev, 360.0, now + 3600).is_none());

    // 3. P2TSURF1 roundtrip + inverted floor rule + fresh uses_min >= 2
    let raw_ts = format!(
        "P2TSURF1\nM\tL\t{now}\t360.000\n\
         F\tL\tDelirium Tablet\trare\t0\t{now}\t3.000\t2.000\t4.000\t3\n\
         S\tL\tRitual Tablet\trare\t0\texplicit.stat_120737942\tbool\t0\t{now}\t15.000\t12.000\t18.000\t3\n\
         P\tL\tRitual Tablet\trare\t0\texplicit.stat_120737942+explicit.stat_4219853180\tbool,ge\t0,40\t{now}\t45.000\t40.000\t52.000\t3\n"
    );
    let ts = crate::tablets::SurfaceStore::load(&raw_ts);
    let ts2 = crate::tablets::SurfaceStore::load(&ts.save());
    assert_eq!(ts, ts2);

    let tab_text = samples(EN).into_iter().find(|(n, _)| *n == "TwoLineOneImplicitItem").unwrap().1;
    let mut tab = parse(&pack, tab_text).unwrap();
    // Has an unknown mod -> inverted floor rule MUST return None (live search)!
    assert!(crate::tablets::estimate_tablet(&pack, &ts, "L", &tab, 360.0, now + 600).is_none());
    // Empty/filler-only affixes on corrupted tablet do NOT match uncorrupted floor F -> None
    tab.lines.retain(|l| !l.kind.is_affix());
    assert!(crate::tablets::estimate_tablet(&pack, &ts, "L", &tab, 360.0, now + 600).is_none());
    // Clean (uncorrupted) fresh tablet matches floor F!
    tab.corrupted = false;
    let f_est = crate::tablets::estimate_tablet(&pack, &ts, "L", &tab, 360.0, now + 600).unwrap();
    assert!(!f_est.is_pair && (f_est.ex - 3.0).abs() < 1e-2);
    // Used tablet (uses=1) -> None!
    tab.tablet_uses = Some(1);
    assert!(crate::tablets::estimate_tablet(&pack, &ts, "L", &tab, 360.0, now + 600).is_none());
}

#[test]
fn unique_ru_base_collision_and_omitted_type() {
    let pack = Pack::load();
    let duality_ru = "\
Класс предмета: Боевые посохи
Редкость: Уникальный
Двойственность
Барьерный боевой посох
--------
Уровень предмета: 84
--------
+31 к максимуму рунического барьера (implicit)
--------
234% увеличение физического урона
+22% к бонусу критического урона
13% повышение скорости атаки
";
    let it = parse(&pack, duality_ru).unwrap();
    assert_eq!(it.unique_en.as_deref(), Some("Duality"));
    assert_eq!(it.base_en, "Warding Quarterstaff");
    let pl = plan(&pack, &it, 0.1, None);
    let q = pl.query(&it, &Shop::default(), 0);
    assert_eq!(q["query"]["name"].as_str(), Some("Duality"));
    assert!(q["query"].get("type").is_none(), "named unique must not send conflicting type: {q}");

    // Ako's Answer on the same Russian base name keeps Barrier Quarterstaff
    let ako_ru = "\
Класс предмета: Боевые посохи
Редкость: Уникальный
Ответ Ако
Барьерный боевой посох
--------
Уровень предмета: 84
";
    let ako = parse(&pack, ako_ru).unwrap();
    assert_eq!(ako.unique_en.as_deref(), Some("Ako's Answer"));
    assert_eq!(ako.base_en, "Barrier Quarterstaff");
}

#[test]
fn uniq_v2_roundtrip_and_stable_merge() {
    use crate::uniq::{Quote, QuoteV2, Quotes};
    let text = "P2UNIQ2\nU\tL\tAstramentis\t10000\t300\t120\t300\t900\t45\t18\t2\t0\t18\t40\n";
    let mut q = Quotes::load(text);
    assert!(q.has_v2("L"));
    let row = q.get("L", "Astramentis", 10000).unwrap();
    assert_eq!((row.low, row.high, row.varied, row.draft), (120.0, 900.0, false, false));
    let v2 = row.v2.as_ref().unwrap();
    assert_eq!((v2.mid, v2.total, v2.sellers, v2.want, v2.usual_sockets, v2.trend_pct), (300.0, 45, 18, 2, 0, Some(18)));
    assert!(v2.has_mid && v2.clean && !v2.high_missing && !v2.vaal_only);
    // Roundtrip v2 keeps all fields intact, v1 stays strictly 6 columns
    let v2_rt = Quotes::load(&q.save_v2());
    assert_eq!(v2_rt.get("L", "Astramentis", 10000).unwrap().v2, Some(v2.clone()));
    let v1_saved = q.save();
    assert!(v1_saved.starts_with("P2UNIQ1\n"));
    assert_eq!(v1_saved.lines().nth(1).unwrap().split('\t').count(), 6);
    // Slightly newer P2UNIQ1 must NOT clobber fresh clean P2UNIQ2 (< 48h old)
    let mut v1 = Quotes::default();
    v1.put("L", "Astramentis", Quote { low: 19.0, high: 19.0, varied: false, when: 10000 + 3600, draft: false, v2: None });
    q.merge(v1, 10000 + 3600);
    assert!(q.get("L", "Astramentis", 10000 + 3600).unwrap().is_clean_v2());
    // But once v2 is >= 48h old and v1 is > 6h fresher, v1 may replace it
    let mut v1_new = Quotes::default();
    let later = 10000 + 50 * 3600;
    v1_new.put("L", "Astramentis", Quote { low: 150.0, high: 400.0, varied: false, when: later, draft: false, v2: None });
    q.merge(v1_new, later);
    assert!(!q.get("L", "Astramentis", later).unwrap().is_clean_v2());
    assert_eq!(q.get("L", "Astramentis", later).unwrap().low, 150.0);
    // Clean v2 with mid clamped/dropped when learn moves low above mid
    let mut q2 = Quotes::load(text);
    q2.learn("L", &crate::uniq::Sight { name: "Astramentis".into(), price: 500.0, rolled: false, clean: true }, 10500);
    assert!(!q2.get("L", "Astramentis", 10500).unwrap().v2.as_ref().unwrap().has_mid);
    let _ = QuoteV2::default();
}

#[test]
fn uniq_v2_math_and_parse_special_flags() {
    use crate::uniq::{binomial_u0, category_usual_sockets, interp_unique_price};
    // Binomial u_0 stays inside [0.002, 0.30] and decreases as total grows
    let u_small = binomial_u0(3, 2, 15);
    let u_big = binomial_u0(3, 2, 500);
    assert!((0.002..=0.30).contains(&u_small) && (0.002..=0.30).contains(&u_big));
    assert!(u_big <= u_small);
    assert!(binomial_u0(3, 3, 500) < 0.01);
    // Piecewise log-linear interpolator is strictly monotone on [u_0, 0.75]
    let mut prev = interp_unique_price(0.0, u_big, 10.0, 50.0, 500.0);
    for i in 1..=20 {
        let u = i as f64 * 0.05;
        let cur = interp_unique_price(u, u_big, 10.0, 50.0, 500.0);
        assert!(cur + 1e-9 >= prev, "non-monotone at u={u}: {prev} -> {cur}");
        prev = cur;
    }
    assert!((interp_unique_price(0.50, u_big, 10.0, 50.0, 500.0) - 50.0).abs() < 1e-6);
    assert!((interp_unique_price(0.75, u_big, 10.0, 50.0, 500.0) - 500.0).abs() < 1e-6);
    // Socket table matches PoE 2
    assert_eq!(category_usual_sockets("Body Armour"), 2);
    assert_eq!(category_usual_sockets("Focus"), 1);
    assert_eq!(category_usual_sockets("Ring"), 0);
    assert_eq!(category_usual_sockets("Unknown"), -1);
    // Parse double_corrupted, Superior Exceptional, and skill_level
    let pack = Pack::load();
    let ex = parse(
        &pack,
        "Item Class: Body Armours\nRarity: Unique\nTabula Rasa\nSuperior Exceptional Garment\n--------\nQuality: +24%\nSockets: S S S S S S\n--------\nGrants Skill: Level 19 Spark\n--------\nTwice Corrupted\n",
    )
    .unwrap();
    assert!(ex.exceptional && ex.corrupted && ex.double_corrupted);
    assert_eq!(ex.skill_level, 19);
    assert_eq!(ex.base_en, "Garment");
    // Currency named "Exceptional ..." must NOT be flagged exceptional
    let ru_ex = parse(
        &pack,
        "Класс предмета: Кольца\nРедкость: Уникальный\nИгниферис\nОбразцовое рубиновое кольцо\n--------\nДарует умение: Лужа крови 19 уровня\n--------\nДважды осквернено\n",
    )
    .unwrap();
    assert!(ru_ex.exceptional && ru_ex.corrupted && ru_ex.double_corrupted);
    assert_eq!(ru_ex.skill_level, 19);
}

#[test]
fn uniq_v2_estimate_matrix_guards() {
    use crate::uniq::{estimate_unique, Quote, QuoteV2, Quotes};
    let pack = Pack::load();
    let base_it = parse(
        &pack,
        "Item Class: Rings\nRarity: Unique\nIgniferis\nRuby Ring\n--------\nItem Level: 80\n",
    )
    .unwrap();
    let pl = plan(&pack, &base_it, 0.1, None);
    let make_q = |low: f32, high: f32, high_missing: bool, total: u32, clean: bool| {
        let mut qs = Quotes::default();
        qs.put(
            "L",
            "Igniferis",
            Quote {
                low,
                high,
                varied: false,
                when: 10000,
                draft: false,
                v2: Some(QuoteV2 {
                    checked: 10000,
                    snap_div: 300.0,
                    mid: 0.0,
                    total,
                    sellers: 10,
                    want: 0,
                    usual_sockets: 0,
                    trend_pct: Some(25),
                    vaal_only: false,
                    has_mid: false,
                    has_random_mod: false,
                    clean,
                    high_missing,
                    high_noisy: false,
                    high_stale: false,
                }),
            },
        );
        qs
    };
    // Flat clean unique with total >= 10 and detailed -> trust 3 (or 2 when not detailed)
    let qs = make_q(5.0, 5.0, false, 30, true);
    let mut det = base_it.clone();
    det.detailed = true;
    let e = estimate_unique(&pack, &qs, "L", &pl, &det, 300.0, 10100).unwrap();
    assert_eq!((e.trust, e.prefix, e.is_range, e.trend_pct), (3, "≈ ", false, Some(25)));
    // high_missing NEVER gets trust 3 (forces trust 1 + chip)
    let qs_miss = make_q(5.0, 5.0, true, 30, true);
    let e_miss = estimate_unique(&pack, &qs_miss, "L", &pl, &det, 300.0, 10100).unwrap();
    assert_eq!((e_miss.trust, e_miss.prefix), (1, "≈ "));
    assert!(!e_miss.chips.is_empty());
    // Double corrupted forces trust 1 + chip
    let mut dc = det.clone();
    dc.corrupted = true;
    dc.double_corrupted = true;
    let e_dc = estimate_unique(&pack, &qs, "L", &pl, &dc, 300.0, 10100).unwrap();
    assert_eq!((e_dc.trust, e_dc.prefix), (1, "≈ "));
    // Extra socket forces trust 1 + chip
    let mut sock = det.clone();
    sock.sockets = 1;
    let e_sock = estimate_unique(&pack, &qs, "L", &pl, &sock, 300.0, 10100).unwrap();
    assert_eq!((e_sock.trust, e_sock.prefix), (1, "≈ "));
    // Wide unique without detailed shows range with trust 1
    let qs_wide = make_q(20.0, 400.0, false, 40, true);
    let e_wide = estimate_unique(&pack, &qs_wide, "L", &pl, &base_it, 300.0, 10100).unwrap();
    assert_eq!((e_wide.trust, e_wide.is_range), (1, true));
    // Low total (< 5) caps trust at 1 + chip
    let qs_few = make_q(5.0, 5.0, false, 3, true);
    let e_few = estimate_unique(&pack, &qs_few, "L", &pl, &det, 300.0, 10100).unwrap();
    assert_eq!(e_few.trust, 1);
    assert!(e_few.chips.iter().any(|c| c.contains("3")));
    // Aged > 132h on cheap unique sets aged=true and trust=1
    let e_old = estimate_unique(&pack, &qs, "L", &pl, &det, 300.0, 10000 + 140 * 3600).unwrap();
    assert!(e_old.aged && e_old.trust == 1);
    // div_ratio <= 0.15 forces trust=1 without scaling down to garbage
    let e_div = estimate_unique(&pack, &qs_wide, "L", &pl, &base_it, 30.0, 10100).unwrap();
    assert_eq!((e_div.trust, e_div.low), (1, 20.0));
}

#[test]
fn unid_candidates_and_special_bases() {
    use crate::icons::Icons;
    use crate::unid::{apply, candidates};
    let pack = Pack::load();
    let icons = Icons::shared();

    // 1. Diamond: 8 уников, все есть в ritual.bin и дают валидный RGBA preview.
    let dia = parse(&pack, "Класс предмета: Самоцветы\nРедкость: Уникальный\nАлмаз\n--------\nНеопознано\n--------\nОсквернено\n").unwrap();
    let dc = candidates(&pack, &dia);
    assert_eq!(dc.len(), 8, "Diamond должен иметь 8 уников: {dc:?}");
    for c in &dc {
        let img = icons.preview(&c.en, &c.base_en).unwrap_or_else(|| panic!("нет превью для {}", c.en));
        assert_eq!(img.px.len(), img.w * img.h * 4);
    }

    // 2. Grand Spectrum на всех 3 базах самоцветов + правильный цвет превью.
    for (base, want_n, dom_ch) in [("Ruby", 2, 0usize), ("Emerald", 1, 1), ("Sapphire", 2, 2)] {
        let it = parse(&pack, &format!("Item Class: Jewels\nRarity: Unique\n{base}\n--------\nUnidentified\n")).unwrap();
        let cs = candidates(&pack, &it);
        assert_eq!(cs.len(), want_n, "{base}: {cs:?}");
        let gs = cs.iter().find(|c| c.en == "Grand Spectrum").unwrap_or_else(|| panic!("нет Grand Spectrum на {base}"));
        let img = icons.preview(&gs.en, &gs.base_en).unwrap();
        let mut sum = [0u64; 3];
        for px in img.px.chunks_exact(4) {
            if px[3] > 200 {
                for ch in 0..3 {
                    sum[ch] += px[ch] as u64;
                }
            }
        }
        assert!(sum[dom_ch] >= sum[(dom_ch + 1) % 3] && sum[dom_ch] >= sum[(dom_ch + 2) % 3], "{base} превью не того цвета: {sum:?}");
    }

    // 3. Русская коллизия «Барьерный боевой посох»: 2 кандидата (Ako's Answer + Duality) и точная база в apply().
    let ru_staff = parse(&pack, "Класс предмета: Боевые посохи\nРедкость: Уникальный\nБарьерный боевой посох\n--------\nНеопознано\n").unwrap();
    let sc = candidates(&pack, &ru_staff);
    assert_eq!(sc.len(), 2, "Барьерный боевой посох должен давать 2 кандидата: {sc:?}");
    let ako = sc.iter().find(|c| c.en == "Ako's Answer").unwrap();
    let dua = sc.iter().find(|c| c.en == "Duality").unwrap();
    assert_eq!(apply(&pack, &ru_staff, ako).base_en, "Barrier Quarterstaff");
    assert_eq!(apply(&pack, &ru_staff, dua).base_en, "Warding Quarterstaff");

    // 4. Runemastered Heavy Belt (1 уник: Waistgate) vs обычный Heavy Belt (3 уника).
    let rm = parse(&pack, "Item Class: Belts\nRarity: Unique\nRunemastered Heavy Belt\n--------\nUnidentified\n").unwrap();
    let rmc = candidates(&pack, &rm);
    assert_eq!(rmc.len(), 1);
    assert_eq!(rmc[0].en, "Waistgate");
    let hb = parse(&pack, "Item Class: Belts\nRarity: Unique\nHeavy Belt\n--------\nUnidentified\n").unwrap();
    assert_eq!(candidates(&pack, &hb).len(), 3);

    // 5. Time-Lost Diamond -> 1-в-1 Against the Darkness.
    let tld = parse(&pack, "Item Class: Jewels\nRarity: Unique\nTime-Lost Diamond\n--------\nUnidentified\n").unwrap();
    let tldc = candidates(&pack, &tld);
    assert_eq!(tldc.len(), 1);
    assert_eq!(tldc[0].en, "Against the Darkness");
}

#[test]
fn unid_eval_uniq_and_lot_rules() {
    use crate::eval::{plan, Shop, Target};
    use crate::lot::Lot;
    use crate::unid::{apply, candidates};
    use crate::uniq::{estimate_unique, expected_sockets, sight, Quote, QuoteV2, Quotes};
    let pack = Pack::load();

    // 1. Prism of Belief: лотерейный (Target::Unidentified = true), ilvl >= 80 автоотмечается, ilvl 76 — нет.
    let dia82 = parse(&pack, "Item Class: Jewels\nRarity: Unique\nDiamond\n--------\nItem Level: 82\n--------\nUnidentified\n--------\nCorrupted\n").unwrap();
    let prism_c = candidates(&pack, &dia82).into_iter().find(|c| c.en == "Prism of Belief").unwrap();
    let prism82 = apply(&pack, &dia82, &prism_c);
    let mut p82 = plan(&pack, &prism82, 0.1, None);
    assert!(p82.rows.iter().any(|r| r.target == Target::Unidentified && r.on));
    assert!(p82.rows.iter().any(|r| r.target == Target::Num("type_filters", "ilvl") && r.on));
    let q_on = p82.query(&prism82, &Shop::default(), 0);
    assert_eq!(q_on["query"]["filters"]["misc_filters"]["filters"]["identified"]["option"], "false");
    for r in &mut p82.rows {
        if r.target == Target::Unidentified {
            r.on = false;
        }
    }
    let q_off = p82.query(&prism82, &Shop::default(), 0);
    assert!(q_off["query"]["filters"]["misc_filters"]["filters"]["identified"].is_null());

    let dia76 = parse(&pack, "Item Class: Jewels\nRarity: Unique\nDiamond\n--------\nItem Level: 76\n--------\nUnidentified\n").unwrap();
    let prism76 = apply(&pack, &dia76, &prism_c);
    let p76 = plan(&pack, &prism76, 0.1, None);
    assert!(p76.rows.iter().any(|r| r.target == Target::Num("type_filters", "ilvl") && !r.on));

    // 2. Grand Spectrum: всегда шлёт `type`, Target::Unidentified = false, estimate_unique & sight = None.
    let ruby_raw = parse(&pack, "Item Class: Jewels\nRarity: Unique\nRuby\n--------\nUnidentified\n").unwrap();
    let gs_c = candidates(&pack, &ruby_raw).into_iter().find(|c| c.en == "Grand Spectrum").unwrap();
    let gs_ruby = apply(&pack, &ruby_raw, &gs_c);
    let mut gs_plan = plan(&pack, &gs_ruby, 0.1, None);
    assert!(gs_plan.rows.iter().any(|r| r.target == Target::Unidentified && !r.on));
    for r in &mut gs_plan.rows {
        if r.target == Target::Base {
            r.on = false;
        }
    }
    let gs_q = gs_plan.query(&gs_ruby, &Shop::default(), 0);
    assert_eq!(gs_q["query"]["name"], "Grand Spectrum");
    assert_eq!(gs_q["query"]["type"], "Ruby");

    let mut qs = Quotes::default();
    let q_flat = |low: f32| Quote {
        low,
        high: low,
        varied: false,
        when: 10000,
        draft: false,
        v2: Some(QuoteV2 { checked: 10000, snap_div: 300.0, total: 50, sellers: 20, clean: true, ..Default::default() }),
    };
    qs.put("L", "Grand Spectrum", q_flat(10.0));
    qs.put("L", "Megalomaniac", q_flat(10.0));
    qs.put("L", "Igniferis", q_flat(5.0));
    assert!(estimate_unique(&pack, &qs, "L", &gs_plan, &gs_ruby, 300.0, 10100).is_none());

    // 3. Megalomaniac: исключён из estimate_unique, а Allocates (Kind::Enchant) отмечается.
    let mega_c = candidates(&pack, &dia82).into_iter().find(|c| c.en == "Megalomaniac").unwrap();
    let mega = apply(&pack, &dia82, &mega_c);
    let mega_plan = plan(&pack, &mega, 0.1, None);
    assert!(mega_plan.rows.iter().any(|r| r.target == Target::Unidentified && !r.on));
    assert!(estimate_unique(&pack, &qs, "L", &mega_plan, &mega, 300.0, 10100).is_none());

    // 4. Дешёвый плоский осквернённый неопознанный уник: чип «Неопознано», НИКОГДА «Осквернено (Ctrl+Alt+C)».
    let ign_raw = parse(&pack, "Класс предмета: Амулеты\nРедкость: Уникальный\nАлый амулет\n--------\nНеопознано\n--------\nОсквернено\n").unwrap();
    let ign_c = candidates(&pack, &ign_raw).into_iter().find(|c| c.en == "Igniferis").unwrap();
    let ign = apply(&pack, &ign_raw, &ign_c);
    let ign_plan = plan(&pack, &ign, 0.1, None);
    assert!(ign_plan.rows.iter().any(|r| r.target == Target::Unidentified && !r.on));
    let est = estimate_unique(&pack, &qs, "L", &ign_plan, &ign, 300.0, 10100).unwrap();
    assert!(est.chips.iter().any(|c| c == "Неопознано"), "нет чипа Неопознано: {:?}", est.chips);
    assert!(!est.chips.iter().any(|c| c.contains("Ctrl+Alt+C")), "лишний Ctrl+Alt+C: {:?}", est.chips);
    // sight() всегда возвращает None для неопознанного.
    let dummy_found = crate::trade::Found::default();
    assert!(sight(&ign_plan, &ign, &Shop::default(), &dummy_found, None).is_none());

    // 5. Врождённые гнёзда (expected_sockets) и Exceptional.
    let dark_raw = parse(&pack, "Item Class: Belts\nRarity: Unique\nFine Belt\n--------\nSockets: S S\n--------\nUnidentified\n").unwrap();
    let dark_c = candidates(&pack, &dark_raw).into_iter().find(|c| c.en == "Darkness Enthroned").unwrap();
    let dark = apply(&pack, &dark_raw, &dark_c);
    assert_eq!(expected_sockets(&dark, None), Some(2));
    let dark_plan = plan(&pack, &dark, 0.1, None);
    assert!(dark_plan.rows.iter().any(|r| r.target == Target::Unidentified && r.on));
    assert!(dark_plan.rows.iter().all(|r| r.target != Target::Num("equipment_filters", "rune_sockets") || !r.on));

    // 6. Lot::badge() для осквернённого + неопознанного лота.
    let mut lot = Lot::default();
    lot.unidentified = true;
    lot.corrupted = true;
    assert_eq!(lot.badge(true), Some("неоп·оскв"));
    assert_eq!(lot.badge(false), Some("unid·corr"));
}

#[test]
fn unid_visual_matcher_accuracy_and_guards() {
    use crate::icons::{Frame, Icons};
    use crate::unid::{candidates, match_icon};
    let pack = Pack::load();
    let icons = Icons::shared();

    // Хелпер: нарисовать иконку из `Icons::preview` на BGRA холст с фоном и опциональной ховер-рамкой / гнёздами.
    let draw_on = |buf: &mut [u8], fw: usize, fh: usize, x0: usize, y0: usize, cell: usize, en: &str, base: &str, bg: [u8; 3], hover_border: bool, h_sockets: bool| {
        let img = icons.preview(en, base).unwrap();
        let ic = *icons.icons_for(en, base).first().unwrap();
        let (pw, ph) = (ic.w * cell, ic.h * cell);
        for dy in 0..ph {
            for dx in 0..pw {
                let (x, y) = (x0 + dx, y0 + dy);
                if x >= fw || y >= fh {
                    continue;
                }
                let sx = (dx * img.w / pw).min(img.w - 1);
                let sy = (dy * img.h / ph).min(img.h - 1);
                let p = &img.px[(sy * img.w + sx) * 4..][..4];
                let a = p[3] as f32 / 255.0;
                let mut r = p[0] as f32 * a + bg[0] as f32 * (1.0 - a);
                let mut g = p[1] as f32 * a + bg[1] as f32 * (1.0 - a);
                let mut b = p[2] as f32 * a + bg[2] as f32 * (1.0 - a);
                if hover_border && (dx < 2 || dy < 2 || dx + 2 >= pw || dy + 2 >= ph) {
                    (r, g, b) = (210.0, 185.0, 130.0);
                }
                if h_sockets {
                    let fx = dx as f32 / cell as f32 - ic.w as f32 * 0.5;
                    let fy = dy as f32 / cell as f32 - ic.h as f32 * 0.5;
                    for scx in [-0.46f32, 0.46f32] {
                        let d2 = (fx - scx) * (fx - scx) + fy * fy;
                        if d2 < 0.30 * 0.30 {
                            (r, g, b) = (18.0, 18.0, 22.0);
                        } else if d2 < 0.38 * 0.38 {
                            (r, g, b) = (165.0, 160.0, 150.0);
                        }
                    }
                }
                let o = (y * fw + x) * 4;
                buf[o] = b.clamp(0.0, 255.0) as u8;
                buf[o + 1] = g.clamp(0.0, 255.0) as u8;
                buf[o + 2] = r.clamp(0.0, 255.0) as u8;
                buf[o + 3] = 255;
            }
        }
    };

    // 1. Осквернённый Prism of Belief на красном фоне + ховер-рамка -> AUTO.
    let dia = parse(&pack, "Item Class: Jewels\nRarity: Unique\nDiamond\n--------\nUnidentified\n--------\nCorrupted\n").unwrap();
    let dc = candidates(&pack, &dia);
    let cell = 53usize; // 1080p
    let (fw, fh) = (200, 200);
    let mut bgra = vec![20u8; fw * fh * 4];
    draw_on(&mut bgra, fw, fh, 70, 70, cell, "Prism of Belief", "Diamond", [95, 18, 18], true, false);
    let r1 = match_icon(icons, &Frame { w: fw, h: fh, px: &bgra }, (96.0, 96.0), 1920, 1080, dc.clone(), 0, false);
    assert_eq!(r1.auto, Some(0), "{}", r1.log_line);
    assert_eq!(r1.ranked[0].en, "Prism of Belief");

    // 2. Соседняя клетка при курсоре на самом краю (cx = 94% левой клетки): 0 прыжков на соседа!
    let mut bgra2 = vec![15u8; fw * fh * 4];
    draw_on(&mut bgra2, fw, fh, 40, 70, cell, "The Adorned", "Diamond", [75, 18, 18], true, false);
    draw_on(&mut bgra2, fw, fh, 40 + cell, 70, cell, "Controlled Metamorphosis", "Diamond", [22, 26, 38], false, false);
    let r2 = match_icon(icons, &Frame { w: fw, h: fh, px: &bgra2 }, (40.0 + 0.94 * cell as f32, 96.0), 1920, 1080, dc.clone(), 0, false);
    assert_eq!(r2.auto, Some(0), "{}", r2.log_line);
    assert_eq!(r2.ranked[0].en, "The Adorned", "перепрыгнул на соседа: {}", r2.log_line);

    // 3. Darkness Enthroned 2×1 с 2 горизонтальными гнёздами -> AUTO.
    let belt = parse(&pack, "Item Class: Belts\nRarity: Unique\nFine Belt\n--------\nSockets: S S\n--------\nUnidentified\n").unwrap();
    let bc = candidates(&pack, &belt);
    let mut bgra3 = vec![16u8; 260 * 180 * 4];
    draw_on(&mut bgra3, 260, 180, 70, 60, cell, "Darkness Enthroned", "Fine Belt", [25, 35, 55], true, true);
    let r3 = match_icon(icons, &Frame { w: 260, h: 180, px: &bgra3 }, (120.0, 86.0), 1920, 1080, bc, 2, false);
    assert_eq!(r3.auto, Some(0), "{}", r3.log_line);
    assert_eq!(r3.ranked[0].en, "Darkness Enthroned");

    // 4. Неразличимые близнецы Shrine Sceptre (Guiding Palm <-> Guiding Palm of the Heart) -> строгий отказ auto == None.
    let scep = parse(&pack, "Item Class: Sceptres\nRarity: Unique\nShrine Sceptre\n--------\nUnidentified\n").unwrap();
    let sc = candidates(&pack, &scep);
    let mut bgra4 = vec![14u8; 320 * 340 * 4];
    draw_on(&mut bgra4, 320, 340, 100, 80, cell, "Guiding Palm of the Heart", "Shrine Sceptre", [20, 24, 34], false, false);
    let r4 = match_icon(icons, &Frame { w: 320, h: 340, px: &bgra4 }, (150.0, 160.0), 1920, 1080, sc, 0, false);
    assert!(r4.auto.is_none(), "неразличимые близнецы не должны автовыбираться: {}", r4.log_line);

    // 5. Квад-сундук (0.5× = 26 px @ 1080p) -> AUTO.
    let mut bgra5 = vec![16u8; 160 * 160 * 4];
    draw_on(&mut bgra5, 160, 160, 60, 60, 26, "From Nothing", "Diamond", [22, 30, 48], false, false);
    let r5 = match_icon(icons, &Frame { w: 160, h: 160, px: &bgra5 }, (73.0, 73.0), 1920, 1080, dc.clone(), 0, false);
    assert_eq!(r5.auto, Some(0), "{}", r5.log_line);
    assert_eq!(r5.ranked[0].en, "From Nothing");

    // 6. Негатив (пустой шум без иконки) -> auto == None.
    let empty = vec![24u8; 160 * 160 * 4];
    let r6 = match_icon(icons, &Frame { w: 160, h: 160, px: &empty }, (80.0, 80.0), 1920, 1080, dc, 0, false);
    assert!(r6.auto.is_none(), "пустой кадр дал ложный AUTO: {}", r6.log_line);
}

#[test]
fn unique_pricing_stage1_math_liquidity_and_parser() {
    use crate::price::{estimate_at, pretty_pair, Liquidity, Listing};
    use crate::uniq::{estimate_unique, Quote, QuoteV2, Quotes};
    let pack = Pack::load();

    // 1. SIDE overrides: stat_67637087 is positive (+1), penalty less stats are (-1), Indigon is neutral (0).
    let find_better = |id: &str| pack.all_stats().into_iter().map(|o| pack.stat_at(o)).find(|s| s.ids.split(' ').next() == Some(id)).map(|s| s.better);
    assert_eq!(find_better("explicit.stat_67637087"), Some(1));
    assert_eq!(find_better("explicit.stat_1633735772"), Some(-1));
    assert_eq!(find_better("explicit.stat_1274947822"), Some(-1));
    assert_eq!(find_better("explicit.stat_2650053239"), Some(0));

    // 2. Astramentis Sect::Total + Implicit must produce non-empty affix_lucks & roll_pct (NOT fall into Branch 4!).
    let astra = parse(
        &pack,
        "Item Class: Amulets\nRarity: Unique\nAstramentis\nStellar Amulet\n--------\nItem Level: 80\n--------\n{ Implicit Modifier }\n+7(5-7) to all Attributes (implicit)\n--------\n{ Unique Modifier }\n+86(50-100) to all Attributes\n",
    )
    .unwrap();
    let astra_plan = plan(&pack, &astra, 0.1, None);
    let mut qs = Quotes::default();
    qs.put(
        "L",
        "Astramentis",
        Quote {
            low: 100.0,
            high: 600.0,
            varied: false,
            when: 10000,
            draft: false,
            v2: Some(QuoteV2 {
                checked: 10000,
                snap_div: 300.0,
                mid: 250.0,
                total: 200,
                sellers: 15,
                want: 1,
                usual_sockets: 0,
                has_mid: true,
                clean: true,
                ..Default::default()
            }),
        },
    );
    let ea = estimate_unique(&pack, &qs, "L", &astra_plan, &astra, 300.0, 10100).unwrap();
    assert!(ea.roll_pct.is_some(), "Astramentis must compute roll_pct from Sect::Total");
    assert!(ea.ex > 150.0 && !ea.is_range);

    // 3. P2UNIQ2 flags bits 128 (high_noisy) & 256 (high_stale) roundtrip + div_cliff low-mid range on Sands of Silk.
    let v2_text = "P2UNIQ2\nU\tL\tAlkem Eira\t10000\t360\t2\t359\t3594\t2000\t10\t2\t0\t\t424\n";
    let loaded = Quotes::load(v2_text);
    let q_ae = loaded.get("L", "Alkem Eira", 10100).unwrap();
    let v_ae = q_ae.v2.as_ref().unwrap();
    assert!(v_ae.high_noisy && v_ae.high_stale && v_ae.has_mid && v_ae.clean);
    let saved = loaded.save_v2();
    assert_eq!(saved.lines().nth(1).unwrap().split('\t').count(), 14);
    assert!(Quotes::load(&saved).get("L", "Alkem Eira", 10100).unwrap().v2.as_ref().unwrap().high_stale);

    // 4. Live Estimate liquidity: Fast, Stale, exact_1div_wall (NOT firing on 100/105/110 div!), and 7 div vs 10 div clearing_low!
    let now = 1_750_000_000u64;
    let mk = |amount: f32, cur: &str, ex: f32, seller: &str, age_h: f32| Listing {
        amount,
        currency: cur.into(),
        ex: Some(ex),
        seller: seller.into(),
        indexed: now - (age_h * 3600.0) as u64,
        ..Default::default()
    };
    // 7 div @ 2 min vs 10-11 div @ 10-20 h -> clearing_low = 7 div (2100 ex), low = 2100, trust <= 2.
    let wall = vec![
        mk(7.0, "divine", 2100.0, "a", 2.0 / 60.0),
        mk(10.0, "divine", 3000.0, "b", 10.0),
        mk(10.0, "divine", 3000.0, "c", 15.0),
        mk(11.0, "divine", 3300.0, "d", 20.0),
        mk(11.0, "divine", 3300.0, "e", 22.0),
    ];
    let ew = estimate_at(&wall, 20, 0, now).unwrap();
    assert_eq!(ew.clearing_low, Some(2100.0));
    assert_eq!(ew.low, 2100.0);
    assert!(ew.trust <= 2 && !ew.exact_1div_wall);

    // Legitimate chase item at 100/105/110 div sitting 60h must NOT be flagged exact_1div_wall and keeps trust 3!
    let chase: Vec<Listing> = (0..8).map(|i| mk(100.0 + i as f32, "divine", (100.0 + i as f32) * 300.0, &format!("c{i}"), 60.0)).collect();
    let ec = estimate_at(&chase, 8, 0, now).unwrap();
    assert!(!ec.exact_1div_wall && ec.trust == 3 && ec.liquidity == Some(Liquidity::Slow));

    // Stale 1-div stub wall with cheap ex listing below -> exact_1div_wall = true, trust = 1.
    let stub = vec![
        mk(5.0, "exalted", 5.0, "s0", 10.0),
        mk(1.0, "divine", 300.0, "s1", 60.0),
        mk(1.0, "divine", 300.0, "s2", 62.0),
        mk(1.0, "divine", 300.0, "s3", 65.0),
        mk(1.0, "divine", 300.0, "s4", 70.0),
        mk(1.0, "divine", 300.0, "s5", 72.0),
    ];
    let es = estimate_at(&stub, 20, 0, now).unwrap();
    assert!(es.exact_1div_wall && es.trust == 1);

    // Fast liquid market (< 3h) -> Liquidity::Fast.
    let fast: Vec<Listing> = (0..8).map(|i| mk(50.0 + i as f32, "exalted", 50.0 + i as f32, &format!("f{i}"), 1.0)).collect();
    assert_eq!(estimate_at(&fast, 50, 0, now).unwrap().liquidity, Some(Liquidity::Fast));

    // 5. pretty_pair: unified div at 0.9–1.1 div, safe on divine == 0 and low > high.
    assert_eq!(pretty_pair(270.0, 330.0, 300.0), (("0,9".into(), "div"), ("1,1".into(), "div")));
    assert_eq!(pretty_pair(330.0, 270.0, 300.0), (("0,9".into(), "div"), ("1,1".into(), "div")));
    assert_eq!(pretty_pair(10.0, 50.0, 0.0), (("10".into(), "ex"), ("50".into(), "ex")));

    // 6. parse.rs scan(): Unicode dash + spaces + thousands separators + "1,234" decimal == false.
    let parsed_dash = parse(
        &pack,
        "Item Class: Rings\nRarity: Unique\nVentor's Gamble\nGold Ring\n--------\nItem Level: 80\n--------\n{ Unique Modifier }\n-10(-20 – -5)% to Fire Resistance\n+1,234 to maximum Life\n",
    )
    .unwrap();
    let res_line = parsed_dash.lines.iter().find(|l| l.text.contains("Fire Resistance")).unwrap().found.as_ref().unwrap();
    assert_eq!((res_line.value, res_line.lo, res_line.hi), (Some(-10.0), -20.0, -5.0));
    let life_line = parsed_dash.lines.iter().find(|l| l.text.contains("maximum Life")).unwrap().found.as_ref().unwrap();
    assert_eq!(life_line.value, Some(1234.0));
    assert!(!life_line.decimal, "comma thousands separator must not set decimal=true");
}

#[test]
fn unique_1div_wall_effective_ceiling_ritual_and_learn() {
    use crate::icons::Seen;
    use crate::price::Market;
    use crate::tags::ritual as ritual_tags;
    use crate::uniq::{effective_ceiling, estimate_unique, rewards, Quote, QuoteV2, Quotes, Sight};

    let pack = Pack::load();
    let mk_q = |low: f32, mid: f32, high: f32, snap_div: f32, has_mid: bool, noisy: bool, stale: bool| Quote {
        low,
        high,
        varied: false,
        when: 10_000,
        draft: false,
        v2: Some(QuoteV2 {
            checked: 10_000,
            snap_div,
            mid,
            total: 1000,
            sellers: 10,
            want: 2,
            usual_sockets: 1,
            has_mid,
            clean: true,
            high_noisy: noisy,
            high_stale: stale,
            ..Default::default()
        }),
    };

    let assert_ceil = |q: &Quote, snap_div: f64, exp_hi: f64, exp_cut: bool| {
        let (hi, cut) = effective_ceiling(q, snap_div);
        assert!(
            (hi - exp_hi).abs() < 0.02 && cut == exp_cut,
            "got ({hi}, {cut}), expected ({exp_hi}, {exp_cut})"
        );
    };

    // 1. False-positive protection: real roll-dependent uniques MUST NOT be cut.
    let surrender = mk_q(2.0, 349.9, 349.9, 349.9, true, true, true);
    assert_ceil(&surrender, 349.9, 349.9, false);
    let covenant = mk_q(2.0, 370.4, 370.4, 370.4, true, true, true);
    assert_ceil(&covenant, 370.4, 370.4, false);
    let acuity = mk_q(15.0, 337.1, 382.8, 382.8, true, true, true);
    assert_ceil(&acuity, 382.8, 382.8, false);
    let spinehail = mk_q(1.0, 200.0, 359.0, 359.0, true, true, true);
    assert_ceil(&spinehail, 359.0, 359.0, false);
    let alkem = mk_q(1.0, 1.0, 531.1, 354.1, true, true, true);
    assert_ceil(&alkem, 354.1, 531.1, false);
    let flat_stale = mk_q(1.0, 0.0, 1.0, 360.0, false, true, true);
    assert_ceil(&flat_stale, 360.0, 1.0, false);
    let noisy_only = mk_q(1.0, 0.0, 382.8, 382.8, false, true, false);
    assert_ceil(&noisy_only, 382.8, 382.8, false);

    // 2. True-positive suppression: Path 2 (raw 1 div) and Path 1 (server-suppressed high == mid).
    let aurseize_raw = mk_q(1.0, 7.5, 379.0, 379.0, true, false, false);
    assert_ceil(&aurseize_raw, 379.0, 7.5, true);
    let aurseize_srv = mk_q(1.0, 7.5, 7.5, 379.0, true, true, true);
    assert_ceil(&aurseize_srv, 379.0, 7.5, true);
    let crown_raw = mk_q(1.0, 1.0, 369.0, 369.0, true, false, false);
    assert_ceil(&crown_raw, 369.0, 1.0, true);
    let ako_stale = mk_q(1.0, 0.0, 378.4, 378.4, false, true, true);
    assert_ceil(&ako_stale, 378.4, 1.0, true);

    // 3. estimate_unique: divine drift invariance (0.7x and 1.5x), roll bar preserved, Branches 2/3/4/5a/5 & unidentified.
    let aur_det = parse(
        &pack,
        "Item Class: Gloves\nRarity: Unique\nAurseize\nLayered Gauntlets\n--------\nItem Level: 80\n--------\n{ Unique Modifier }\n55(40-60)% increased Armour and Evasion\n46(40-50)% increased Rarity of Items found\n",
    )
    .unwrap();
    let aur_plan = plan(&pack, &aur_det, 0.1, None);
    let mut qs = Quotes::default();
    qs.put("L", "Aurseize", aurseize_raw.clone());
    qs.put("L", "Ako's Answer", ako_stale.clone());
    qs.put("L", "Atziri's Acuity", acuity.clone());

    for live_div in [265.0f32, 379.0, 570.0] {
        let e = estimate_unique(&pack, &qs, "L", &aur_plan, &aur_det, live_div, 10_100).unwrap();
        assert!(e.market_ceiling_cut, "ceiling_cut must survive divine drift live_div={live_div}");
        assert!(e.roll_pct.is_some(), "roll bar must stay visible when ceiling_cut with mid");
        assert!(e.market_high < 12.0 && e.ex <= 12.0, "price must stay capped near mid, got ex={} mhi={}", e.ex, e.market_high);
        assert_eq!((e.prefix, e.is_range, e.trust), ("≈ ", false, 1));
    }

    // Branch 5a (has_spike: u_max=0.75, u_k=0.50) -> clean range without "≥ " or "+".
    let aur_spike = parse(
        &pack,
        "Item Class: Gloves\nRarity: Unique\nAurseize\nLayered Gauntlets\n--------\nItem Level: 80\n--------\n{ Unique Modifier }\n55(40-60)% increased Armour and Evasion\n45(40-50)% increased Rarity of Items found\n",
    )
    .unwrap();
    let aur_spike_plan = plan(&pack, &aur_spike, 0.1, None);
    let e_spike = estimate_unique(&pack, &qs, "L", &aur_spike_plan, &aur_spike, 379.0, 10_100).unwrap();
    assert_eq!((e_spike.prefix, e_spike.is_range, e_spike.disp_hi_plus, e_spike.trust), ("", true, false, 1));

    // Ctrl+C (!detailed) on Aurseize -> Branch 4 clean range `1 – 7,5 ex` (disp_hi_plus = false).
    let mut aur_brief = aur_det.clone();
    aur_brief.detailed = false;
    let e_brief = estimate_unique(&pack, &qs, "L", &aur_plan, &aur_brief, 379.0, 10_100).unwrap();
    assert!(e_brief.is_range && !e_brief.disp_hi_plus && e_brief.market_ceiling_cut && e_brief.high < 8.0);

    // Unidentified with ceiling_cut (both Path 2 raw and Path 1 server-suppressed) -> None.
    let mut aur_unid = aur_det.clone();
    aur_unid.unidentified = true;
    assert!(estimate_unique(&pack, &qs, "L", &aur_plan, &aur_unid, 379.0, 10_100).is_none());
    let mut qs_srv = Quotes::default();
    qs_srv.put("L", "Aurseize", aurseize_srv);
    assert!(estimate_unique(&pack, &qs_srv, "L", &aur_plan, &aur_unid, 379.0, 10_100).is_none());

    // Item-state chip (double_corrupted) must outrank "1 div wall" chip.
    let mut aur_dc = aur_det.clone();
    aur_dc.corrupted = true;
    aur_dc.double_corrupted = true;
    let e_dc = estimate_unique(&pack, &qs, "L", &aur_plan, &aur_dc, 379.0, 10_100).unwrap();
    assert!(e_dc.chips[0].contains("Double") || e_dc.chips[0].contains("Осквернено"), "chips={:?}", e_dc.chips);

    // Branch 3 & Branch 2 skip on cut flat unique (Ako's Answer: low=1, eff_high=1).
    let ako_it = parse(&pack, "Item Class: Shields\nRarity: Unique\nAko's Answer\nSplintered Tower Shield\n--------\nItem Level: 80\n").unwrap();
    let ako_plan = plan(&pack, &ako_it, 0.1, None);
    let mut ako_det = ako_it.clone();
    ako_det.detailed = true;
    let e_ako = estimate_unique(&pack, &qs, "L", &ako_plan, &ako_det, 378.4, 10_100).unwrap();
    assert_eq!((e_ako.prefix, e_ako.trust, e_ako.is_range, e_ako.market_ceiling_cut), ("≈ ", 1, false, true));
    let mut ako_cor = ako_det.clone();
    ako_cor.corrupted = true;
    let e_ako_cor = estimate_unique(&pack, &qs, "L", &ako_plan, &ako_cor, 378.4, 10_100).unwrap();
    assert_eq!((e_ako_cor.prefix, e_ako_cor.trust), ("≈ ", 1));
    assert!(e_ako_cor.chips.iter().any(|c| c.contains("Corrupted") || c.contains("Осквернено")));

    // 4. Ritual rewards(): worth() ranking & tags::ritual() formatting.
    let mkt_json = br#"{"league":"L","latest_epoch":10000,"items":[{"name":"Divine Orb","price_ex":379.0},{"name":"Chaos Orb","price_ex":15.0}]}"#;
    let mkt = Market::from_site(mkt_json).unwrap();
    let seen = vec![
        Seen { col: 0, row: 0, w: 1, h: 1, names: vec!["Aurseize".into()] },
        Seen { col: 1, row: 0, w: 1, h: 1, names: vec!["Ako's Answer".into()] },
        Seen { col: 2, row: 0, w: 1, h: 1, names: vec!["Chaos Orb".into()] },
    ];
    let r = rewards(&pack, &mkt, &qs, "L", &seen, 10_100);
    // Chaos Orb (15 ex) MUST outrank cut Aurseize (sqrt(1*7.5)=2.74 ex) and Ako's Answer (1 ex)!
    assert_eq!(r[0].guesses[0].name, pack.item(crate::pack::Ns::Item, "Chaos Orb").unwrap().ru);
    let g_aur = r.iter().find(|x| x.at.0 == 0).unwrap().guesses[0].clone();
    let g_ako = r.iter().find(|x| x.at.0 == 1).unwrap().guesses[0].clone();
    assert!(g_aur.ceiling_cut && !g_aur.noisy && g_aur.price == Some((1.0, 7.5)));
    assert!(g_ako.ceiling_cut && g_ako.stale && !g_ako.noisy && g_ako.price == Some((1.0, 1.0)));

    let tags = ritual_tags(&r, &[], &mkt, (0.0, 0.0, 64.0));
    let t_aur = tags.iter().find(|t| t.on.0 == 0.0).unwrap();
    let t_ako = tags.iter().find(|t| t.on.0 == 64.0).unwrap();
    assert_eq!(t_aur.lines, vec![("1–7,5".into(), "ex")]);
    assert_eq!(t_ako.lines, vec![("1".into(), "ex")]);

    // 5. Quotes::learn() guard against high_stale quotes (never resurrect 1 ex – 1 div!).
    let mut ql = Quotes::default();
    ql.put("L", "Ako's Answer", ako_stale.clone());
    // Rolled sight -> ignored
    ql.learn("L", &Sight { name: "Ako's Answer".into(), price: 500.0, rolled: true, clean: true }, 10_200);
    assert_eq!(ql.get("L", "Ako's Answer", 10_200).unwrap().high, 378.4);
    assert!(ql.get("L", "Ako's Answer", 10_200).unwrap().v2.as_ref().unwrap().high_stale);
    // Clean unrolled < 48h -> ignored
    ql.learn("L", &Sight { name: "Ako's Answer".into(), price: 50.0, rolled: false, clean: true }, 10_000 + 24 * 3600);
    assert_eq!(ql.get("L", "Ako's Answer", 10_000 + 24 * 3600).unwrap().low, 1.0);
    // Clean unrolled >= 48h with NO floor spike (still 1 ex) -> keeps v2 & high_stale intact!
    let t49 = 10_000 + 49 * 3600;
    ql.learn("L", &Sight { name: "Ako's Answer".into(), price: 1.0, rolled: false, clean: true }, t49);
    let q_no_spike = ql.get("L", "Ako's Answer", t49).unwrap();
    assert!(q_no_spike.v2.as_ref().is_some_and(|v| v.high_stale && v.clean));
    // Clean unrolled >= 48h WITH real floor spike (50 ex) -> draft from 50 ex, never 50 – 378 ex!
    ql.learn("L", &Sight { name: "Ako's Answer".into(), price: 50.0, rolled: false, clean: true }, t49);
    let q_spike = ql.get("L", "Ako's Answer", t49).unwrap();
    assert_eq!((q_spike.low, q_spike.high, q_spike.draft), (50.0, 50.0, true));
    assert!(q_spike.v2.is_none());
}

#[test]
fn stage3_pack_has_stat_id_and_syntax() {
    use crate::helper::valid_stat_id_syntax;
    let pack = Pack::load();
    // Реальные stat ID из пакета (explicit, implicit, pseudo) и с опцией `|<num>`
    assert!(pack.has_stat_id("explicit.stat_1570770415"));
    assert!(pack.has_stat_id("explicit.stat_1570770415|42"));
    assert!(pack.has_stat_id("explicit.stat_3299347043"));
    assert!(!pack.has_stat_id("explicit.stat_999999999999"));
    assert!(!pack.has_stat_id("explicit.stat_abc"));
    assert!(!pack.has_stat_id(""));

    assert!(valid_stat_id_syntax("explicit.stat_12345"));
    assert!(valid_stat_id_syntax("implicit.stat_12345|7"));
    assert!(valid_stat_id_syntax("enchant.stat_99"));
    assert!(valid_stat_id_syntax("pseudo.pseudo_total_life"));
    assert!(!valid_stat_id_syntax("crafted.stat_12345"));
    assert!(!valid_stat_id_syntax("explicit.stat_12345|abc"));
    assert!(!valid_stat_id_syntax("explicit.stat_"));
    assert!(!valid_stat_id_syntax("pseudo.pseudo_BAD"));
}

#[test]
fn stage3_limiter_signed_i64_multirule_and_phases() {
    let origin = Instant::now();
    // 1. Uptime 5 с + foreign() в окне 21600 с (500/600): не ломает короткие окна игрока (10/60/300 с), но блокирует помощника.
    let mut lim = Limiter::new(&[(5, 10), (15, 60), (30, 300), (600, 21600)]);
    let t5 = origin + Duration::from_secs(5);
    let hdr_500 = Resp {
        status: 200,
        headers: vec![
            ("x-rate-limit-rules".into(), "Ip".into()),
            ("x-rate-limit-ip".into(), "5:10:60,15:60:120,30:300:300,600:21600:3600".into()),
            ("x-rate-limit-ip-state".into(), "0:10:0,0:60:0,0:300:0,500:21600:0".into()),
        ],
        body: vec![],
    };
    lim.learn(&hdr_500, t5);
    assert!(lim.is_learned() && lim.has_window_at_least(3600));
    // Игрок по Alt+E должен проходить мгновенно: 500 чужих хитов из прошлого не застряли в origin!
    assert_eq!(lim.wait(t5), Duration::ZERO);
    assert!(lim.can_fit(1, t5));
    // А помощнику нельзя: 500/600 > 50%.
    assert!(!lim.helper_search_ok(1, t5));
    assert_eq!(lim.long_window_usage(t5), Some((500, 600)));

    // 1b. Новое урезанное окно GGG 300/6ч: порог <= 50% (148+2=150 ок, 149+2=151 стоп, 235/300 стоп).
    let mut lim300 = Limiter::new(&[(5, 10), (15, 60), (30, 300), (600, 21600)]);
    lim300.learn(
        &Resp {
            status: 200,
            headers: vec![
                ("x-rate-limit-rules".into(), "Ip".into()),
                ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,300:21600:3600".into()),
                ("x-rate-limit-ip-state".into(), "0:10:0,0:60:0,0:300:0,148:21600:0".into()),
            ],
            body: vec![],
        },
        t5,
    );
    assert_eq!(lim300.long_window_usage(t5), Some((148, 300)));
    assert!(lim300.helper_search_ok(2, t5));
    assert!(!lim300.helper_search_ok(3, t5));
    lim300.learn(
        &Resp {
            status: 200,
            headers: vec![
                ("x-rate-limit-rules".into(), "Ip".into()),
                ("x-rate-limit-ip".into(), "5:10:60,15:60:300,30:300:1800,300:21600:3600".into()),
                ("x-rate-limit-ip-state".into(), "0:10:0,0:60:0,0:300:0,235:21600:0".into()),
            ],
            body: vec![],
        },
        t5,
    );
    assert_eq!(lim300.long_window_usage(t5), Some((235, 300)));
    assert!(!lim300.helper_search_ok(1, t5));

    // 2. Мульти-правила `Ip,Account`: отдельные RuleBucket без двойного учёта.
    let mut multi = Limiter::new(&[(5, 10)]);
    let hdr_multi = Resp {
        status: 200,
        headers: vec![
            ("x-rate-limit-rules".into(), "Ip,Account".into()),
            ("x-rate-limit-ip".into(), "5:10:60,15:60:120,30:300:300,600:21600:3600".into()),
            ("x-rate-limit-ip-state".into(), "0:10:0,1:60:0,1:300:0,10:21600:0".into()),
            ("x-rate-limit-account".into(), "5:10:60,15:60:120,30:300:300,600:21600:3600".into()),
            ("x-rate-limit-account-state".into(), "0:10:0,1:60:0,1:300:0,10:21600:0".into()),
        ],
        body: vec![],
    };
    multi.learn(&hdr_multi, t5);
    // При 1/15 и 1/30 и 10/600 оба бакета независимы и пропускают steps_left=2: (1+2)*4=12 <= 15.
    assert!(multi.helper_search_ok(2, t5));
    assert!(multi.can_fit(4, t5));

    // 3. Фазовые проверки HelpFind -> HelpFetch1 -> HelpFetch2 (без самоблокировки!).
    let mut cli = Client::default();
    assert!(!cli.helper_learned());
    assert!(!cli.helper_ready_find(2, t5));

    // Учим реальные заголовки search + fetch через 1 нормальный поиск
    struct BootHttp;
    impl Http for BootHttp {
        fn send(&self, _m: &str, _h: &str, path: &str, _body: Option<&str>) -> Result<Resp, String> {
            if path.contains("/fetch/") {
                Ok(Resp {
                    status: 200,
                    headers: vec![
                        ("x-rate-limit-rules".into(), "Ip".into()),
                        ("x-rate-limit-ip".into(), "12:4:60,16:12:60".into()),
                        ("x-rate-limit-ip-state".into(), "1:4:0,1:12:0".into()),
                    ],
                    body: br#"{"result":[]}"#.to_vec(),
                })
            } else {
                Ok(Resp {
                    status: 200,
                    headers: vec![
                        ("x-rate-limit-rules".into(), "Ip".into()),
                        ("x-rate-limit-ip".into(), "5:10:60,15:60:120,30:300:300,600:21600:3600".into()),
                        ("x-rate-limit-ip-state".into(), "1:10:0,1:60:0,1:300:0,10:21600:0".into()),
                    ],
                    body: br#"{"id":"q1","total":15,"result":["a1","a2","a3","a4","a5","a6","a7","a8","a9","a10","a11","a12"]}"#.to_vec(),
                })
            }
        }
    }
    let _ = cli.find(&BootHttp, "L", "{}").unwrap();
    let _ = cli.fetch(&BootHttp, &["a1".into()], "q1").unwrap();
    assert!(cli.helper_learned());

    // Через 15 с после обычного поиска оба коротких окна чисты -> HelpFind готов!
    let t_idle = Instant::now() + Duration::from_secs(15);
    assert!(cli.helper_ready_find(2, t_idle));
    assert!(cli.helper_ready_fetch1(2, t_idle));

    // Проверяем фазы напрямую на Limiter:
    // после HelpFind (search.hit) search в 10с окне занят -> helper_search_ok=false, но fetch всё ещё свободен (HelpFetch1=true)
    // после HelpFetch1 (fetch.hit) fetch в 4с окне имеет u=1 -> helper_fetch_ok(1, true)=true (HelpFetch2 разрешён!),
    // а при втором внешнем fetch (u=2) -> helper_fetch_ok(1, true)=false (внешняя нагрузка стопорит HelpFetch2!).
    let mut f_lim = Limiter::new(&[(12, 4), (16, 12)]);
    f_lim.learn(
        &Resp {
            status: 200,
            headers: vec![
                ("x-rate-limit-rules".into(), "Ip".into()),
                ("x-rate-limit-ip".into(), "12:4:60,16:12:60".into()),
                ("x-rate-limit-ip-state".into(), "0:4:0,0:12:0".into()),
            ],
            body: vec![],
        },
        t5,
    );
    assert!(f_lim.helper_fetch_ok(2, false, t5));
    f_lim.hit(t5); // HelpFetch1
    assert!(!f_lim.helper_fetch_ok(1, false, t5));
    assert!(f_lim.helper_fetch_ok(1, true, t5)); // HelpFetch2 допускает наш собственный 1 хит
    f_lim.hit(t5); // Внешний /fetch (например, игрок) -> u=2 в 4с окне
    assert!(!f_lim.helper_fetch_ok(1, true, t5)); // Стоп!
}

#[test]
fn stage3_helper_client_isolation_and_desk_named_hold() {
    use crate::trade::HelperErr;
    use std::cell::Cell;

    struct CountHttp<F: Fn() -> Result<Resp, String>> {
        calls: Cell<usize>,
        make: F,
    }
    impl<F: Fn() -> Result<Resp, String>> Http for CountHttp<F> {
        fn send(&self, _m: &str, _h: &str, _path: &str, _body: Option<&str>) -> Result<Resp, String> {
            self.calls.set(self.calls.get() + 1);
            (self.make)()
        }
    }

    let learn_clean = |c: &mut Client| {
        let now = Instant::now();
        c.search.learn(
            &Resp {
                status: 200,
                headers: vec![
                    ("x-rate-limit-rules".into(), "Ip".into()),
                    ("x-rate-limit-ip".into(), "5:10:60,15:60:120,30:300:300,600:21600:3600".into()),
                    ("x-rate-limit-ip-state".into(), "0:10:0,0:60:0,0:300:0,0:21600:0".into()),
                ],
                body: vec![],
            },
            now,
        );
        c.fetch.learn(
            &Resp {
                status: 200,
                headers: vec![
                    ("x-rate-limit-rules".into(), "Ip".into()),
                    ("x-rate-limit-ip".into(), "12:4:60,16:12:60".into()),
                    ("x-rate-limit-ip-state".into(), "0:4:0,0:12:0".into()),
                ],
                body: vec![],
            },
            now,
        );
    };

    // 1. Холодный старт (!learned): 0 HTTP-вызовов, NotReady!
    let mut desk = Desk::default();
    let probe = CountHttp { calls: Cell::new(0), make: || Err("should not be called".into()) };
    assert!(matches!(desk.client.helper_find(&probe, "L", "{}", 2), Err(HelperErr::NotReady)));
    assert_eq!(probe.calls.get(), 0);

    // 2. После learn_clean и reset_limit() -> learned сбрасывается -> снова NotReady с 0 HTTP-вызовами!
    learn_clean(&mut desk.client);
    assert!(desk.client.helper_learned());
    desk.reset_limit();
    assert!(!desk.client.helper_learned());
    assert!(matches!(desk.client.helper_find(&probe, "L", "{}", 2), Err(HelperErr::NotReady)));
    assert_eq!(probe.calls.get(), 0);

    // 3. helper_find при 429: ровно 1 попытка (0 ретраев), парсит Retry-After, учит search-лимитер, НЕ трогает Desk::hold!
    learn_clean(&mut desk.client);
    let h429 = CountHttp {
        calls: Cell::new(0),
        make: || Ok(Resp { status: 429, headers: vec![("Retry-After".into(), "120".into())], body: vec![] }),
    };
    assert!(matches!(
        desk.client.helper_find(&h429, "L", "{}", 2),
        Err(HelperErr::Backoff { status: 429, retry_after: Some(120), .. })
    ));
    assert_eq!(h429.calls.get(), 1);
    assert!(desk.client.search.is_blocked(Instant::now()));
    assert!(!desk.held()); // Desk::hold игрока не мутирован помощником

    // 4. helper_find при сетевом таймауте: ровно 1 попытка (0 ретраев), хит записан в search-лимитер до отправки!
    let mut c_to = Client::default();
    learn_clean(&mut c_to);
    let h_to = CountHttp { calls: Cell::new(0), make: || Err("timeout".into()) };
    assert!(matches!(c_to.helper_find(&h_to, "L", "{}", 2), Err(HelperErr::Backoff { status: 0, .. })));
    assert_eq!(h_to.calls.get(), 1);
    // Поскольку хит записан в 10с окно, повторный helper_ready_find сейчас false (1 != 0)
    assert!(!c_to.helper_ready_find(1, Instant::now()));

    // 5. helper_find при 403 (Cloudflare): ровно 1 попытка (0 ретраев на второй хост), Backoff { status: 403 }.
    let mut c_403 = Client::default();
    learn_clean(&mut c_403);
    let h_403 = CountHttp { calls: Cell::new(0), make: || Ok(Resp { status: 403, headers: vec![], body: vec![] }) };
    assert!(matches!(c_403.helper_find(&h_403, "L", "{}", 2), Err(HelperErr::Backoff { status: 403, .. })));
    assert_eq!(h_403.calls.get(), 1);

    // 6. Desk::named() при активном hold обязан вернуть Err(Trouble::Limit) с 0 HTTP-вызовами!
    let mut desk2 = Desk::default();
    let p = Pack::load();
    let it = parse(&p, SWORD).unwrap();
    let pl = plan(&p, &it, 0.1, None);
    let err429 = CountHttp {
        calls: Cell::new(0),
        make: || Ok(Resp { status: 429, headers: vec![("Retry-After".into(), "90".into())], body: vec![] }),
    };
    assert!(matches!(desk2.search(&err429, "L", &pl, &it, &Shop::default(), How::Auto), Err(Trouble::Limit(_))));
    assert!(desk2.held());
    let before_calls = err429.calls.get();
    assert!(matches!(desk2.named(&err429, "L", "Aurseize"), Err(Trouble::Limit(_))));
    assert_eq!(err429.calls.get(), before_calls);
    assert!(desk2.next(Instant::now()) >= Duration::from_secs(60));
}

#[test]
fn stage3_helper_validation_query_lots_and_state() {
    use crate::helper::*;
    let pack = Pack::load();

    let valid_stat = "explicit.stat_3299347043";
    assert!(pack.has_stat_id(valid_stat));

    let mk_task = |kind: &str, name: &str, item_type: Option<&str>, steps: Vec<StepSpec>| TaskSpec {
        lease_id: "lease-abc-123".into(),
        expires_in: 180,
        league: "Dawn of the Hunt".into(),
        kind: kind.into(),
        name: name.into(),
        item_name: None,
        item_type: item_type.map(str::to_string),
        map_tier: None,
        rarity: None,
        steps,
    };
    let low_step = StepSpec { slot: "low".into(), corrupted: Some(false), filters: vec![], count_min: 0, ..Default::default() };
    let high_step = StepSpec {
        slot: "high".into(),
        corrupted: Some(false),
        filters: vec![FilterSpec { id: valid_stat.into(), min: Some(50.0), max: None }],
        count_min: 1,
        ..Default::default()
    };

    // Валидные задачи: уник, Grand Spectrum с type, камень
    let t_uniq = mk_task("unique", "Aurseize", None, vec![low_step.clone(), high_step.clone()]);
    assert!(validate_task(&pack, &t_uniq, "Dawn of the Hunt", "Dawn of the Hunt").is_ok());

    let t_gs = mk_task("unique", "Grand Spectrum", Some("Ruby"), vec![low_step.clone()]);
    assert!(validate_task(&pack, &t_gs, "Dawn of the Hunt", "Dawn of the Hunt").is_ok());

    let t_gem = mk_task("gem", "Spark (Level 20)", None, vec![low_step.clone()]);
    assert!(validate_task(&pack, &t_gem, "Dawn of the Hunt", "Dawn of the Hunt").is_ok());

    // Отклонённые задачи
    assert!(validate_task(&pack, &t_uniq, "Standard", "Dawn of the Hunt").is_err()); // чужая лига
    assert!(validate_task(&pack, &t_uniq, "Dawn of the Hunt", "").is_err()); // пустая site_league
    assert!(validate_task(&pack, &mk_task("unique", "Fake Unique XYZ", None, vec![low_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());
    assert!(validate_task(&pack, &mk_task("unique", "Grand Spectrum", None, vec![low_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());
    assert!(validate_task(&pack, &mk_task("unique", "Aurseize", Some("Ruby"), vec![low_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());
    assert!(validate_task(&pack, &mk_task("gem", "Fake Gem XYZ (Level 20)", None, vec![low_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());
    assert!(validate_task(&pack, &mk_task("gem", "Spark (Level 20)", None, vec![low_step.clone(), high_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());

    // mid запрещён в начальной задаче, но разрешён в validate_step(..., allow_mid = true)
    let mid_step = StepSpec {
        slot: "mid".into(),
        corrupted: Some(false),
        filters: vec![FilterSpec { id: valid_stat.into(), min: None, max: Some(-10.0) }],
        count_min: 1,
        ..Default::default()
    };
    assert!(validate_task(&pack, &mk_task("unique", "Aurseize", None, vec![low_step.clone(), mid_step.clone()]), "Dawn of the Hunt", "Dawn of the Hunt").is_err());
    assert!(validate_step(&pack, &mid_step, false, true).is_ok());

    // Неизвестный stat id или min > max -> Err
    let bad_stat = StepSpec {
        slot: "high".into(),
        corrupted: None,
        filters: vec![FilterSpec { id: "explicit.stat_999999999".into(), min: Some(1.0), max: None }],
        count_min: 1,
        ..Default::default()
    };
    assert!(validate_step(&pack, &bad_stat, false, false).is_err());
    let bad_minmax = StepSpec {
        slot: "high".into(),
        corrupted: None,
        filters: vec![FilterSpec { id: valid_stat.into(), min: Some(100.0), max: Some(50.0) }],
        count_min: 1,
        ..Default::default()
    };
    assert!(validate_step(&pack, &bad_minmax, false, false).is_err());

    // Локальная сборка trade2 JSON: corrupted=false/true/None, count vs and, min & max
    let q_high: serde_json::Value = serde_json::from_str(&build_trade_query(&t_uniq, &high_step)).unwrap();
    assert_eq!(q_high["query"]["name"], "Aurseize");
    assert_eq!(q_high["query"]["status"]["option"], "securable");
    assert_eq!(q_high["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"], "false");
    assert_eq!(q_high["query"]["stats"][0]["type"], "and");
    assert_eq!(q_high["query"]["stats"][0]["filters"][0]["id"], valid_stat);
    assert_eq!(q_high["query"]["stats"][0]["filters"][0]["value"]["min"], 50.0);

    let count_step = StepSpec {
        slot: "high".into(),
        corrupted: Some(true),
        filters: vec![
            FilterSpec { id: valid_stat.into(), min: Some(10.0), max: None },
            FilterSpec { id: "explicit.stat_1570770415".into(), min: None, max: Some(-5.0) },
        ],
        count_min: 1,
        ..Default::default()
    };
    let q_cnt: serde_json::Value = serde_json::from_str(&build_trade_query(&t_uniq, &count_step)).unwrap();
    assert_eq!(q_cnt["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"], "true");
    assert_eq!(q_cnt["query"]["stats"][0]["type"], "count");
    assert_eq!(q_cnt["query"]["stats"][0]["value"]["min"], 1);
    assert_eq!(q_cnt["query"]["stats"][0]["filters"][1]["value"]["max"], -5.0);

    let q_none_cor: serde_json::Value = serde_json::from_str(&build_trade_query(
        &t_uniq,
        &StepSpec { slot: "low".into(), corrupted: None, filters: vec![], count_min: 0, ..Default::default() },
    ))
    .unwrap();
    assert!(q_none_cor["query"]["filters"]["misc_filters"]["filters"].get("corrupted").is_none());
    assert_eq!(q_none_cor["query"]["filters"]["misc_filters"]["filters"]["mirrored"]["option"], "false");

    // extract_lots и salt_seller(lease_id, account): разная соль на разные lease_id, пустой аккаунт -> "", флаги fl
    assert_eq!(salt_seller("lease-1", ""), "");
    let s1 = salt_seller("lease-1", "PlayerOne");
    let s2 = salt_seller("lease-2", "PlayerOne");
    assert_eq!(s1.len(), 8);
    assert_ne!(s1, s2);

    let raw_items = vec![
        serde_json::json!({
            "listing": {
                "indexed": "2026-12-30T01:00:00Z",
                "account": { "name": "Alice" },
                "price": { "amount": 5.0, "currency": "exalted" }
            },
            "item": {
                "corrupted": true,
                "mirrored": true,
                "twiceCorrupted": true,
                "sanctified": true,
                "sockets": [{}, {}]
            }
        }),
        serde_json::json!({
            "listing": {
                "indexed": "2026-12-30T01:05:00Z",
                "account": { "name": "" },
                "price": { "amount": 1.0, "currency": "divine" }
            },
            "item": {}
        }),
    ];
    let lots = extract_lots(&raw_items, "lease-xyz");
    assert_eq!(lots.len(), 2);
    assert_eq!((lots[0].a, lots[0].c.as_str(), lots[0].sk, lots[0].fl), (5.0, "exalted", 2, 1 | 2 | 4 | 8));
    assert_eq!(lots[0].s, salt_seller("lease-xyz", "Alice"));
    assert_eq!((lots[1].a, lots[1].c.as_str(), lots[1].s.as_str(), lots[1].sk, lots[1].fl), (1.0, "divine", "", 0, 0));

    // HelperState: атомарный save/load, 6ч квота (72), очистка будущих меток t > now, backoff 900->1800->3600 и сброс на success
    let dir = std::env::temp_dir().join(format!("ws_helper_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut st = HelperState::default();
    st.enabled = true;
    let now = 1_800_000_000u64;
    for i in 0..(SELF_CAP_6H - 1) {
        st.record_hit(now - 100 + i as u64);
    }
    st.helper_hits_unix.push(now + 9999); // метка из будущего (откат часов) — должна отброситься
    st.helper_hits_unix.push(now - WINDOW_6H - 10); // протухшая (> 6ч) — должна отброситься
    assert_eq!(st.hits_in_6h(now), SELF_CAP_6H - 1);
    assert!(st.can_spend(1, now));
    assert!(!st.can_spend(2, now));
    // Адаптивная квота: 300/6ч -> 36 (~12%), 600/6ч -> 72, узкий лимит -> минимум 12.
    assert_eq!(HelperState::effective_cap_6h(Some(300)), 36);
    assert_eq!(HelperState::effective_cap_6h(Some(600)), 72);
    assert_eq!(HelperState::effective_cap_6h(Some(60)), 12);
    assert!(!st.can_spend_cap(1, 36, now));

    assert_eq!(st.apply_backoff(None, now), 900);
    assert_eq!(st.apply_backoff(None, now), 1800);
    assert_eq!(st.apply_backoff(Some(50_000), now), WINDOW_6H); // clamp до 21600
    assert!(!st.can_spend(1, now));

    st.record_success(now + WINDOW_6H + 10);
    assert_eq!(st.backoff_step, 0);
    assert_eq!(st.today(now + WINDOW_6H + 10), 1);

    // Лёгкий тест лимитов и 2× медленный стартовый режим до первого Alt+E игрока
    let pq: serde_json::Value = serde_json::from_str(&build_limit_probe_query()).unwrap();
    assert_eq!(pq["query"]["status"]["option"], "securable");
    assert_eq!(pq["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "unique");
    assert_eq!(step_gap_secs(false), STEP_GAP_SECS * 2);
    assert_eq!(step_gap_secs(true), STEP_GAP_SECS);
    assert_eq!(task_delay_secs(None, false), MIN_TASK_DELAY_SECS * 2);
    assert_eq!(task_delay_secs(None, true), MIN_TASK_DELAY_SECS);
    assert_eq!(task_delay_secs(Some(420), false), 840);
    assert_eq!(task_delay_secs(Some(420), true), 420);
    assert_eq!(task_delay_secs(Some(2500), false), 3600);

    // Журнал помощника для меню: summarize_step, ограничение MAX_HISTORY, совместимость JSON без поля history
    let old_st: HelperState = serde_json::from_str(r#"{"enabled":true,"client_id":"abcdefgh1234"}"#).unwrap();
    assert!(old_st.history.is_empty());
    let sum_step = StepSpec {
        slot: "low".into(),
        corrupted: Some(false),
        sockets_min: None,
        sockets_max: None,
        uses_min: None,
        map_filters: None,
        filters: vec![],
        count_min: 0,
    };
    let sum_rep = StepReport {
        slot: "low".into(),
        total: 42,
        fetched: 3,
        lots: vec![
            CompactLot { a: 10.0, c: "exalted".into(), t: 100, s: "a".into(), sk: 0, fl: 0 },
            CompactLot { a: 5.0, c: "exalted".into(), t: 100, s: "a".into(), sk: 0, fl: 0 },
            CompactLot { a: 25.0, c: "exalted".into(), t: 100, s: "b".into(), sk: 0, fl: 0 },
        ],
    };
    let si = summarize_step(None, &pack, &sum_step, &sum_rep);
    assert_eq!((si.total, si.fetched, si.sellers), (42, 3, 2));
    assert_eq!((si.min_price.as_str(), si.p25_price.as_str(), si.max_price.as_str()), ("5 ex", "10 ex", "25 ex"));
    assert_eq!(format_rel_age(1000, 1020), "только что");
    assert_eq!(format_rel_age(1000, 1300), "5м");
    assert_eq!(format_rel_age(1000, 8200), "2ч");
    assert_eq!(format_rel_age(1000, 100_000), "1д");
    let mut hist_st = HelperState::default();
    for i in 0..(MAX_HISTORY + 5) {
        hist_st.push_history(HelperLogEntry {
            ts: 1000 + i as u64,
            name: format!("Item{i}"),
            kind: "unique".into(),
            league: "L".into(),
            status: "ok".into(),
            note: String::new(),
            steps: vec![si.clone()],
        });
    }
    assert_eq!(hist_st.history.len(), MAX_HISTORY);
    assert_eq!(hist_st.history[0].name, format!("Item{}", MAX_HISTORY + 4));
    hist_st.clear_history();
    assert!(hist_st.history.is_empty());

    st.save(&dir);
    let loaded = HelperState::load(&dir);
    assert_eq!(loaded, st);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn choice_memory_shrine_sceptre_family_transfers_delta_and_updates_live() {
    use crate::eval::{Baseline, ChoiceMemory, MemScope, MEM_TTL};
    let pack = Pack::load();
    let mind = parse(
        &pack,
        "Item Class: Sceptres\nRarity: Unique\nGuiding Palm of the Mind\nShrine Sceptre\n--------\nSpirit: 61 (augmented)\n--------\nItem Level: 80\n--------\nGrants Skill: Level 18 Purity of Lightning\n--------\n\
{ Unique Modifier }\n39% reduced Spirit\n{ Unique Modifier }\nGain 29% of Damage as Extra Lightning Damage\n\
{ Unique Modifier }\nAllies in your Presence deal 1 to 50(56-70) added Attack Lightning Damage\n\
{ Unique Modifier }\n60% of your Base Life Regeneration is granted to Allies in your Presence\n\
{ Unique Modifier }\n+28(20-30) to Dexterity\n{ Unique Modifier }\n26% increased Light Radius\n\
{ Unique Modifier }\nGrants effect of Guided Tempest Shrine\n--------\nCorrupted\n",
    )
    .unwrap();
    let eye = parse(
        &pack,
        "Item Class: Sceptres\nRarity: Unique\nGuiding Palm of the Eye\nShrine Sceptre\n--------\nSpirit: 58 (augmented)\n--------\nItem Level: 82\n--------\nGrants Skill: Level 17 Purity of Ice\n--------\n\
{ Unique Modifier }\n42% reduced Spirit\n{ Unique Modifier }\nGain 28% of Damage as Extra Cold Damage\n\
{ Unique Modifier }\nAllies in your Presence deal 15(15-23) to 26(28-35) added Attack Cold Damage\n\
{ Unique Modifier }\n61% of your Base Life Regeneration is granted to Allies in your Presence\n\
{ Unique Modifier }\n+29(20-30) to Intelligence\n{ Unique Modifier }\n29% increased Light Radius\n\
{ Unique Modifier }\nGrants effect of Guided Freezing Shrine\n--------\nCorrupted\n",
    )
    .unwrap();

    let mut mem = ChoiceMemory::default();
    let t0 = std::time::Instant::now();
    let mut p_mind = plan(&pack, &mind, 0.1, None);
    let b_mind = Baseline::of(&p_mind);

    // По умолчанию для уник-скипетра: Дух выключен, уменьшение духа включено, режим Exact.
    let spirit_row = |p: &Plan| p.rows.iter().position(|r| r.target == Target::Num("equipment_filters", "spirit")).unwrap();
    let red_row = |p: &Plan| p.rows.iter().position(|r| matches!(&r.target, Target::Stat(ids) if ids[0] == "explicit.stat_3984865854")).unwrap();
    let ilvl_row = |p: &Plan| p.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(!p_mind.rows[spirit_row(&p_mind)].on);
    assert!(p_mind.rows[red_row(&p_mind)].on);
    assert_eq!(p_mind.preset, Preset::Exact);

    // Пользователь включает Дух, выключает уменьшение духа и ставит Быструю цену.
    let sr = spirit_row(&p_mind);
    let rr = red_row(&p_mind);
    p_mind.rows[sr].on = true;
    p_mind.rows[rr].on = false;
    p_mind.range(Preset::Quick);

    let snap = mem.sync("Dawn", &mind, &b_mind, &p_mind, None, t0).unwrap();
    assert_eq!(snap.scope, MemScope::Base);
    assert!(snap.can_cycle);
    assert!(!snap.pinned);
    assert_eq!(snap.mins_left, 15);
    assert!(snap.applied);

    // Открываем другой вид Длани на той же базе Shrine Sceptre: дельта переносится, числа свежие, моды Eye целы.
    let mut p_eye = plan(&pack, &eye, 0.1, None);
    let b_eye = Baseline::of(&p_eye);
    let snap2 = mem.apply("Dawn", &eye, &b_eye, &mut p_eye, t0 + std::time::Duration::from_secs(60)).unwrap();
    assert_eq!(snap2.scope, MemScope::Base);
    assert!(snap2.applied);
    assert!(p_eye.chosen);
    assert_eq!(p_eye.preset, Preset::Quick);
    assert!(p_eye.rows[spirit_row(&p_eye)].on);
    assert_eq!(p_eye.rows[spirit_row(&p_eye)].min, Some(55.0)); // 58 * 0.95 = 55.1 -> 55
    assert!(!p_eye.rows[red_row(&p_eye)].on);
    // Собственные моды Eye (холод / интеллект) остались включены.
    assert!(p_eye.rows.iter().any(|r| r.on && r.text.contains("Intelligence")));
    assert!(p_eye.rows.iter().any(|r| r.on && r.text.contains("Extra Cold")));

    // Обновление на лету: на Eye дополнительно включаем ilvl -> правило обновляется.
    let ir = ilvl_row(&p_eye);
    p_eye.rows[ir].on = true;
    let snap3 = mem.sync("Dawn", &eye, &b_eye, &p_eye, Some(snap2.scope), t0 + std::time::Duration::from_secs(70)).unwrap();
    assert_eq!(snap3.scope, MemScope::Base);

    // Снова открываем Mind — теперь и ilvl=80 включился!
    let mut p_mind2 = plan(&pack, &mind, 0.1, None);
    let b_mind2 = Baseline::of(&p_mind2);
    let snap4 = mem.apply("Dawn", &mind, &b_mind2, &mut p_mind2, t0 + std::time::Duration::from_secs(120)).unwrap();
    assert!(snap4.applied);
    assert!(p_mind2.rows[ilvl_row(&p_mind2)].on);
    assert_eq!(p_mind2.rows[ilvl_row(&p_mind2)].min, Some(80.0));

    // Сужаем область: Base -> Class -> Unique (теперь правило только на Mind, Eye не подхватывает).
    let s_cls = mem.cycle_scope("Dawn", &mind, MemScope::Base, true, t0 + std::time::Duration::from_secs(130)).unwrap();
    assert_eq!(s_cls.scope, MemScope::Class);
    let s_uni = mem.cycle_scope("Dawn", &mind, MemScope::Class, true, t0 + std::time::Duration::from_secs(131)).unwrap();
    assert_eq!(s_uni.scope, MemScope::Unique);
    let mut p_eye2 = plan(&pack, &eye, 0.1, None);
    let b_eye2 = Baseline::of(&p_eye2);
    assert!(mem.apply("Dawn", &eye, &b_eye2, &mut p_eye2, t0 + std::time::Duration::from_secs(132)).is_none());

    // Изоляция по лиге.
    let mut p_mind3 = plan(&pack, &mind, 0.1, None);
    let b_mind3 = Baseline::of(&p_mind3);
    assert!(mem.apply("Standard", &mind, &b_mind3, &mut p_mind3, t0 + std::time::Duration::from_secs(135)).is_none());

    // Закрепление переживает MEM_TTL; снятие булавки + истечение MEM_TTL сбрасывает правило.
    let pinned = mem.toggle_pin("Dawn", &mind, MemScope::Unique, true, t0 + std::time::Duration::from_secs(140)).unwrap();
    assert!(pinned.pinned);
    let far = t0 + MEM_TTL + std::time::Duration::from_secs(600);
    assert!(mem.apply("Dawn", &mind, &b_mind3, &mut p_mind3, far).is_some());
    let unpinned = mem.toggle_pin("Dawn", &mind, MemScope::Unique, true, far).unwrap();
    assert!(!unpinned.pinned);
    let expired = far + MEM_TTL + std::time::Duration::from_secs(1);
    let mut p_mind4 = plan(&pack, &mind, 0.1, None);
    let b_mind4 = Baseline::of(&p_mind4);
    assert!(mem.apply("Dawn", &mind, &b_mind4, &mut p_mind4, expired).is_none());
}

#[test]
fn choice_memory_tablets_and_waystones_share_class_scope_and_keep_ilvl() {
    use crate::eval::{Baseline, ChoiceMemory, MemScope};
    let pack = Pack::load();

    // Плитки (TowerAugment): разные базы и редкости (Magic -> Rare) делят одну группу Class.
    let breach = parse(
        &pack,
        "Item Class: Tablet\nRarity: Magic\nBreach Precursor Tablet\n--------\nItem Level: 81\n--------\n{ Prefix Modifier \"X\" (Tier: 1) }\n5% increased Quantity of Items found in your Maps\n",
    )
    .unwrap();
    let ritual = parse(
        &pack,
        "Item Class: Tablet\nRarity: Rare\nDoom Tablet\nRitual Precursor Tablet\n--------\nItem Level: 82\n--------\n{ Prefix Modifier \"X\" (Tier: 1) }\n6% increased Quantity of Items found in your Maps\n",
    )
    .unwrap();

    let mut mem = ChoiceMemory::default();
    let now = std::time::Instant::now();
    let mut p1 = plan(&pack, &breach, 0.1, None);
    let b1 = Baseline::of(&p1);
    let ilvl1 = p1.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(!p1.rows[ilvl1].on);
    p1.rows[ilvl1].on = true;

    let snap1 = mem.sync("Dawn", &breach, &b1, &p1, None, now).unwrap();
    assert_eq!(snap1.scope, MemScope::Class);

    let mut p2 = plan(&pack, &ritual, 0.1, None);
    let b2 = Baseline::of(&p2);
    let snap2 = mem.apply("Dawn", &ritual, &b2, &mut p2, now + std::time::Duration::from_secs(10)).unwrap();
    assert_eq!(snap2.scope, MemScope::Class);
    assert!(snap2.applied);
    let ilvl2 = p2.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(p2.rows[ilvl2].on);
    assert_eq!(p2.rows[ilvl2].min, Some(82.0));

    // Сброс удаляет правило.
    assert!(mem.reset("Dawn", &ritual, MemScope::Class));
    let mut p3 = plan(&pack, &ritual, 0.1, None);
    let b3 = Baseline::of(&p3);
    assert!(mem.apply("Dawn", &ritual, &b3, &mut p3, now + std::time::Duration::from_secs(20)).is_none());

    // Путевые камни (Map): разные тиры (T15 -> T14) тоже идут одной группой Class.
    let t15 = parse(
        &pack,
        "Item Class: Waystones\nRarity: Rare\nUnholy Expedition\nWaystone (Tier 15)\n--------\nMonster Level: 79\nItem Rarity: +29% (augmented)\nPack Size: +7% (augmented)\nWaystone Drop Chance: +110% (augmented)\n--------\nItem Level: 82\n",
    )
    .unwrap();
    let t14 = parse(
        &pack,
        "Item Class: Waystones\nRarity: Rare\nGrim Path\nWaystone (Tier 14)\n--------\nMonster Level: 78\nItem Rarity: +24% (augmented)\nPack Size: +5% (augmented)\nWaystone Drop Chance: +90% (augmented)\n--------\nItem Level: 81\n",
    )
    .unwrap();
    let mut pm1 = plan(&pack, &t15, 0.1, None);
    let bm1 = Baseline::of(&pm1);
    let bonus1 = pm1.rows.iter().position(|r| r.target == Target::Num("map_filters", "map_bonus")).unwrap();
    pm1.rows[bonus1].on = false;
    pm1.range(Preset::Quick);
    let ms1 = mem.sync("Dawn", &t15, &bm1, &pm1, None, now).unwrap();
    assert_eq!(ms1.scope, MemScope::Class);

    let mut pm2 = plan(&pack, &t14, 0.1, None);
    let bm2 = Baseline::of(&pm2);
    let ms2 = mem.apply("Dawn", &t14, &bm2, &mut pm2, now + std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(ms2.scope, MemScope::Class);
    assert!(ms2.applied);
    let bonus2 = pm2.rows.iter().position(|r| r.target == Target::Num("map_filters", "map_bonus")).unwrap();
    assert!(!pm2.rows[bonus2].on);
    assert_eq!(pm2.preset, Preset::Quick);
}

#[test]
fn choice_memory_all_categories_synonyms_trials_gems_and_currency_guard() {
    use crate::eval::{Baseline, ChoiceMemory, MemScope};
    let pack = Pack::load();
    let mut mem = ChoiceMemory::default();
    let now = std::time::Instant::now();

    // 1. Все категории с trade_category и синонимы имеют русское название в class_label.
    for cat in [
        "Amulet", "Belt", "Ring", "Body Armour", "Boots", "Gloves", "Helmet", "Quiver", "Shield", "TowerShield",
        "Targe", "CrestShield", "Focus", "Buckler", "Bow", "Crossbow", "Claw", "Dagger", "One Hand Axe",
        "One Hand Mace", "One Hand Sword", "Two Hand Axe", "Two Hand Mace", "Two Hand Sword", "Spear", "Flail",
        "Sceptre", "Staff", "Warstaff", "Wand", "Talisman", "TrapTool", "Jewel", "Flask", "Charm", "UtilityFlask",
        "TowerAugment", "Map", "Relic", "ExpeditionLogbook", "MiscMapItem", "Active Skill Gem", "MetaSkillGem",
    ] {
        let ru = crate::lot::class_label(ChoiceMemory::class_key(cat), true);
        assert_ne!(ru, cat, "missing ru class_label for {cat}");
    }

    // 2. MiscMapItem (Djinn Barya -> Inscribed Ultimatum): единый класс, запоминает ilvl.
    let barya = parse(&pack, "Item Class: Trial Coins\nRarity: Normal\nDjinn Barya\n--------\nItem Level: 79\n").unwrap();
    let ult = parse(&pack, "Item Class: Inscribed Ultimatum\nRarity: Normal\nInscribed Ultimatum\n--------\nItem Level: 78\n").unwrap();
    let mut pb = plan(&pack, &barya, 0.1, None);
    let bb = Baseline::of(&pb);
    let ib = pb.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(!pb.rows[ib].on);
    pb.rows[ib].on = true;
    let sb = mem.sync("Dawn", &barya, &bb, &pb, None, now).unwrap();
    assert_eq!(sb.scope, MemScope::Class);

    let mut pu = plan(&pack, &ult, 0.1, None);
    let bu = Baseline::of(&pu);
    let su = mem.apply("Dawn", &ult, &bu, &mut pu, now + std::time::Duration::from_secs(5)).unwrap();
    assert!(su.applied);
    let iu = pu.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(pu.rows[iu].on);
    assert_eq!(pu.rows[iu].min, Some(78.0));

    // 3. UtilityFlask (Cleansing Charm) <-> Charm (Amethyst Charm) делят класс Charm.
    let c1 = parse(&pack, "Item Class: Charms\nRarity: Magic\nCleansing Charm\n--------\nItem Level: 75\n").unwrap();
    let c2 = parse(&pack, "Item Class: Charms\nRarity: Magic\nAmethyst Charm\n--------\nItem Level: 80\n").unwrap();
    let mut pc1 = plan(&pack, &c1, 0.1, None);
    let bc1 = Baseline::of(&pc1);
    let ic1 = pc1.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    pc1.rows[ic1].on = true;
    assert_eq!(mem.sync("Dawn", &c1, &bc1, &pc1, None, now).unwrap().scope, MemScope::Class);
    let mut pc2 = plan(&pack, &c2, 0.1, None);
    let bc2 = Baseline::of(&pc2);
    assert!(mem.apply("Dawn", &c2, &bc2, &mut pc2, now).unwrap().applied);
    let ic2 = pc2.rows.iter().position(|r| r.target == Target::Num("type_filters", "ilvl")).unwrap();
    assert!(pc2.rows[ic2].on);

    // 4. TowerShield <-> Shield объединены при области Class.
    assert_eq!(ChoiceMemory::class_key("TowerShield"), ChoiceMemory::class_key("Shield"));
    assert_eq!(ChoiceMemory::class_key("Active Skill Gem"), ChoiceMemory::class_key("MetaSkillGem"));

    // 5. Валюта без фильтров (Divine Orb) не создаёт память.
    let div = parse(&pack, "Item Class: Stackable Currency\nRarity: Currency\nDivine Orb\n--------\nStack Size: 1/20\n").unwrap();
    let p_div = plan(&pack, &div, 0.1, None);
    let b_div = Baseline::of(&p_div);
    assert!(mem.sync("Dawn", &div, &b_div, &p_div, None, now).is_none());
}
