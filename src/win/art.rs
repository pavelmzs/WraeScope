//! Картинки вещей в раскрытых лотах. Берутся с сервера игры (не с trade2, его лимит не тратится),
//! по одной и только для лота, который открыл игрок. Повторно — из папки icons/items.

use super::net::{log, WinHttp};
use super::paint::{Canvas, Rect};
use crate::png::{decode, Img};
use std::sync::{Arc, Mutex};

enum Slot {
    Want,
    Loading,
    Ready(Arc<Img>),
    Failed,
}

/// Столько картинок держим в памяти, остальные лежат на диске.
const KEEP: usize = 12;
static SLOTS: Mutex<Vec<(String, Slot)>> = Mutex::new(Vec::new());

/// Картинка по пути из лота, вписанная в `r` без искажений. Если её ещё нет, встанет в очередь на загрузку.
pub fn draw(c: &Canvas, path: &str, r: Rect, alpha: f32) {
    let img = {
        let Ok(mut s) = SLOTS.lock() else { return };
        match s.iter().position(|x| x.0 == path) {
            Some(i) => {
                // недавно показанное — в конец, вытесняется самое старое
                let x = s.remove(i);
                let img = if let Slot::Ready(i) = &x.1 { Some(i.clone()) } else { None };
                s.push(x);
                img
            }
            None => {
                if s.len() >= KEEP {
                    if let Some(i) = s.iter().position(|x| !matches!(x.1, Slot::Loading)) {
                        s.remove(i);
                    }
                }
                s.push((path.into(), Slot::Want));
                None
            }
        }
    };
    if let Some(i) = img {
        let k = (r.w / i.w as f32).min(r.h / i.h as f32);
        let (w, h) = (i.w as f32 * k, i.h as f32 * k);
        c.picture(&i, Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h), alpha);
    }
}

/// Не получилось раньше — при следующем предмете пробуем ещё раз.
pub fn retry() {
    if let Ok(mut s) = SLOTS.lock() {
        s.retain(|x| !matches!(x.1, Slot::Failed))
    }
}

/// Загрузить то, чего не хватило при рисовании; `done` вызывается, когда что-то появилось.
pub fn load(done: impl FnOnce() + Send + 'static) {
    let want: Vec<String> = match SLOTS.lock() {
        Ok(mut s) => s.iter_mut().filter(|x| matches!(x.1, Slot::Want)).map(|x| { x.1 = Slot::Loading; x.0.clone() }).collect(),
        _ => return,
    };
    if want.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new().name("art".into()).stack_size(512 << 10).spawn(move || {
        let http = WinHttp::new();
        let dir = super::config::dir().join("icons").join("items");
        for path in want {
            let img = one(&http, &dir, &path);
            if let Ok(mut s) = SLOTS.lock() {
                if let Some(x) = s.iter_mut().find(|x| x.0 == path) {
                    x.1 = img.map_or(Slot::Failed, |i| Slot::Ready(Arc::new(i)));
                }
            }
        }
        done();
    });
}

fn one(http: &WinHttp, dir: &std::path::Path, path: &str) -> Option<Img> {
    // имя файла — число из адреса: в адресе есть символы, которых в имени быть не может
    let file = dir.join(format!("{:016x}.png", crate::pack::fnv(path)));
    if let Some(i) = std::fs::read(&file).ok().and_then(|b| decode(&b)) {
        return Some(i);
    }
    let r = http.icon(path).ok()?;
    let img = if r.status == 200 { decode(&r.body) } else { None };
    if img.is_none() {
        log(&format!("картинка вещи: не PNG (ответ {})", r.status));
        return None;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(file, &r.body);
    img
}
