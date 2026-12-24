//! Какая лига сейчас выбрана и подходят ли к ней курсы. Без Windows, чтобы проверять тестами.

use crate::price::Market;

/// Лига на случай, когда сайт ещё ни разу не ответил.
pub const DEFAULT_LEAGUE: &str = "Conquerors of Wraeclast";
const MAGIC: &[u8] = b"P2L1\n";

/// Лига для поиска и курсов. `chosen` — из настроек, пусто значит «Как на сайте»;
/// `site` — что сайт в последний раз назвал текущей. Лига загруженных курсов сюда не входит:
/// они могли остаться от прошлого выбора.
pub fn current<'a>(chosen: &'a str, site: &'a str) -> &'a str {
    [chosen, site].into_iter().find(|l| !l.is_empty()).unwrap_or(DEFAULT_LEAGUE)
}

/// Проверить лигу в ответе сайта. `asked` — какую просили (пусто — текущую), `guess` — какую считаем текущей.
pub fn check(mut m: Market, asked: &str, guess: &str) -> Result<Market, String> {
    if m.league.is_empty() {
        m.league = if asked.is_empty() { guess } else { asked }.into();
    } else if !asked.is_empty() {
        if m.league.to_lowercase() != asked.to_lowercase() {
            return Err(format!("сайт прислал курсы другой лиги: {}", m.league));
        }
        m.league = asked.into(); // в настройках имя могли набрать другим регистром
    }
    Ok(m)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrived {
    /// Курсы не той лиги, что выбрана сейчас: ответ опоздал, не берём.
    Stale,
    /// Курсы взяты, лига прежняя.
    Same,
    /// Курсы взяты, и оказалось, что лига сайта другая: искать нужно заново.
    Moved,
}

/// Пришли курсы, которые просили для лиги `asked`.
pub fn arrive(chosen: &str, site: &mut String, market: &mut Market, asked: &str, m: Market) -> Arrived {
    let before = current(chosen, site).to_string();
    if asked.is_empty() {
        *site = m.league.clone();
    }
    let now = current(chosen, site);
    if m.league != now {
        return Arrived::Stale;
    }
    let moved = before != now;
    *market = m;
    if moved { Arrived::Moved } else { Arrived::Same }
}

/// Курсы чужой лиги выбросить: лучше никаких, чем неверные.
pub fn drop_foreign(chosen: &str, site: &str, market: &mut Market) {
    if market.league != current(chosen, site) {
        *market = Market::default();
    }
}

/// Кэш курсов вместе с лигой сайта.
pub fn save(site: &str, market: &Market) -> Vec<u8> {
    [MAGIC, site.as_bytes(), b"\n", &market.to_bytes()].concat()
}

/// Файл прошлых версий тоже читается, но лига сайта в нём неизвестна.
pub fn load(b: &[u8]) -> (String, Market) {
    let (site, body) = match b.strip_prefix(MAGIC).and_then(|r| r.iter().position(|c| *c == b'\n').map(|i| (&r[..i], &r[i + 1..]))) {
        Some((s, r)) => (String::from_utf8(s.to_vec()).unwrap_or_default(), r),
        None => (String::new(), b),
    };
    (site, Market::from_bytes(body).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates(league: &str, divine: u32) -> Market {
        Market::from_site(format!(r#"{{"league":"{league}","latest_epoch":5,"items":[{{"name":"Divine Orb","price_ex":{divine}}}]}}"#).as_bytes()).unwrap()
    }

    #[test]
    fn back_to_site_league_forgets_manual_one() {
        // выбрана Standard, курсы её же, лига сайта ещё не известна
        let (mut site, mut m) = (String::new(), rates("Standard", 100));
        assert_eq!(current("Standard", &site), "Standard");
        // «Как на сайте»: старая лига не остаётся ни в поиске, ни в курсах
        assert_eq!(current("", &site), DEFAULT_LEAGUE);
        drop_foreign("", &site, &mut m);
        assert_eq!((m.len(), m.divine), (0, 0.0));
        // сайт назвал другую лигу: поиск повторить
        assert_eq!(arrive("", &mut site, &mut m, "", rates("New", 300)), Arrived::Moved);
        assert_eq!((current("", &site), m.league.as_str(), m.divine), ("New", "New", 300.0));
        // обычное обновление поиск не трогает
        assert_eq!(arrive("", &mut site, &mut m, "", rates("New", 310)), Arrived::Same);
        // туда и обратно: лигу сайта помним, гадать не нужно
        drop_foreign("Standard", &site, &mut m);
        assert_eq!(m.len(), 0);
        assert_eq!(arrive("Standard", &mut site, &mut m, "Standard", rates("Standard", 100)), Arrived::Same);
        assert_eq!(current("", &site), "New");
    }

    #[test]
    fn late_answers_are_ignored() {
        // просили A, потом выбрали B
        let (mut site, mut m) = (String::from("S"), Market::default());
        assert_eq!(arrive("B", &mut site, &mut m, "A", rates("A", 1)), Arrived::Stale);
        assert_eq!(m.len(), 0);
        // опоздал ответ «как на сайте»: курсы не берём, но лигу сайта запоминаем
        assert_eq!(arrive("B", &mut site, &mut m, "", rates("S2", 2)), Arrived::Stale);
        assert_eq!((site.as_str(), m.len()), ("S2", 0));
        assert_eq!(arrive("B", &mut site, &mut m, "B", rates("B", 3)), Arrived::Same);
        // опоздал ответ ручной лиги, а выбрана уже «Как на сайте»
        drop_foreign("", &site, &mut m);
        assert_eq!(arrive("", &mut site, &mut m, "B", rates("B", 3)), Arrived::Stale);
        assert_eq!((current("", &site), m.len()), ("S2", 0));
    }

    #[test]
    fn same_league_keeps_rates() {
        let mut m = rates("S", 7);
        drop_foreign("S", "S", &mut m);
        drop_foreign("", "S", &mut m);
        assert_eq!(m.divine, 7.0);
    }

    #[test]
    fn site_answer_is_checked() {
        assert!(check(rates("Other", 1), "Standard", "Standard").is_err());
        assert_eq!(check(rates("standard", 1), "Standard", "Standard").unwrap().league, "Standard");
        assert_eq!(check(rates("New", 1), "", "Old").unwrap().league, "New");
        assert_eq!(check(rates("", 1), "", "Old").unwrap().league, "Old");
        assert_eq!(check(rates("", 1), "Standard", "Standard").unwrap().league, "Standard");
    }

    #[test]
    fn cache_keeps_site_league() {
        let (site, m) = load(&save("New", &rates("Standard", 9)));
        assert_eq!((site.as_str(), m.league.as_str(), m.divine), ("New", "Standard", 9.0));
        let (site, m) = load(&save("New", &Market::default()));
        assert_eq!((site.as_str(), m.len()), ("New", 0));
        let (site, m) = load(&rates("Standard", 9).to_bytes());
        assert_eq!((site.as_str(), m.league.as_str()), ("", "Standard"));
        assert_eq!(load(b"junk").1.len(), 0);
        assert_eq!(load(b"P2L1\nabc").1.len(), 0);
    }
}
