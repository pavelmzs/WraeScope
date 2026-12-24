//! Только для проверки окна без игры: cargo run --features demo. Лоты отдаёт локальный сервер DEMO_HTTP.
use super::net::WinHttp;
use crate::{price::Market, trade::{Http, Resp}};

pub struct Demo(pub WinHttp);

pub fn market() -> Result<Market, String> {
    Market::from_site(br#"{"league":"Conquerors of Wraeclast","latest_epoch":1798066800,"items":[{"name":"Divine Orb","price_ex":301.11},{"name":"Chaos Orb","price_ex":13.85},{"name":"Vaal Orb","price_ex":4.07}]}"#)
}

impl Http for Demo {
    fn send(&self, m: &str, host: &str, path: &str, body: Option<&str>) -> Result<Resp, String> {
        let h = std::env::var("DEMO_HTTP").unwrap_or("127.0.0.1:8899".into());
        // порт второго адреса на единицу больше: так проверяется переход между адресами
        let h = if host.starts_with("www") { h } else { h.replace("8899", "8900") };
        self.0.request(m, &h, path, body, false, std::time::Duration::from_secs(9))
    }
}

/// Строки книги экспедиции, как будто их прочитали с экрана 2560x1440.
pub fn rewards(pack: &crate::pack::Pack, m: &Market, list: &str) -> Vec<crate::scan::Found> {
    use crate::scan::*;
    let lines: Vec<Vec<Word>> = list.split(';').enumerate().map(|(i, s)| vec![Word { text: s.into(), x: 0.0, y: 104.0 + i as f32 * 63.0, w: 100.0, h: 20.0 }]).collect();
    items(&Names::new(pack, m), &lines, 90.0..110.0)
}

/// DEMO_FAULT: hang — окно зависает, пока клавиши нажаты, crash — программа падает, panic — паника.
pub fn fault() {
    match std::env::var("DEMO_FAULT").as_deref() {
        Ok("hang") => std::thread::sleep(std::time::Duration::from_secs(5)),
        Ok("crash") => unsafe { std::ptr::write_volatile(std::ptr::without_provenance_mut::<u8>(16), 1) },
        Ok("panic") => panic!("проверка"),
        _ => {}
    }
}
