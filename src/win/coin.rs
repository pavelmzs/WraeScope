//! Иконки валют из игры. Сами картинки в программу не вложены: она берёт их с официального сервера
//! игры (web.poecdn.com) и складывает в папку icons. Пока иконки нет, вместо неё пишется название.

use super::net::{log, WinHttp};
use super::paint::Canvas;
use crate::png::{decode, Img};
use std::sync::{Arc, Mutex};

/// Код валюты на trade2 и адрес картинки.
const LIST: &str = include_str!("../../data/icons.txt");

#[derive(Clone)]
enum Slot {
    /// Нужна, ещё не запрошена.
    Want,
    Loading,
    Ready(Arc<Img>),
    Failed,
}

static SLOTS: Mutex<Vec<(&'static str, Slot)>> = Mutex::new(Vec::new());

fn full(code: &str) -> &str {
    match code {
        "div" => "divine",
        "ex" => "exalted",
        c => c,
    }
}

fn find(code: &str) -> Option<(&'static str, &'static str)> {
    let code = full(code);
    LIST.lines().filter_map(|l| l.split_once(' ')).find(|l| l.0 == code)
}

/// Короткое название, когда иконки нет.
pub fn short(code: &str) -> &str {
    match code {
        "divine" => "div",
        "exalted" => "ex",
        c => c,
    }
}

fn image(code: &str) -> Option<Arc<Img>> {
    let (id, _) = find(code)?;
    let mut s = SLOTS.lock().ok()?;
    match s.iter().find(|x| x.0 == id) {
        Some((_, Slot::Ready(i))) => Some(i.clone()),
        Some(_) => None,
        None => {
            s.push((id, Slot::Want));
            None
        }
    }
}

/// Готова ли иконка. Если ещё нет, она попадёт в очередь на загрузку.
pub fn ready(code: &str) -> bool {
    image(code).is_some()
}

/// Иконка `size` на `size` с центром в (x, y).
pub fn draw(c: &Canvas, code: &str, x: f32, y: f32, size: f32, alpha: f32) {
    if let Some(i) = image(code) {
        c.image(&i, x - size / 2.0, y - size / 2.0, size, alpha)
    }
}

/// Не получилось раньше — при следующем предмете пробуем ещё раз.
pub fn retry() {
    if let Ok(mut s) = SLOTS.lock() {
        s.retain(|x| !matches!(x.1, Slot::Failed))
    }
}

/// Загрузить всё, чего не хватило при рисовании; `done` вызывается, когда что-то появилось.
pub fn load(done: impl FnOnce() + Send + 'static) {
    let want: Vec<&'static str> = match SLOTS.lock() {
        Ok(mut s) => s.iter_mut().filter(|x| matches!(x.1, Slot::Want)).map(|x| { x.1 = Slot::Loading; x.0 }).collect(),
        _ => return,
    };
    if want.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new().name("icons".into()).stack_size(512 << 10).spawn(move || {
        let http = WinHttp::new();
        let dir = super::config::dir().join("icons");
        for id in want {
            let img = one(&http, &dir, id);
            if let Ok(mut s) = SLOTS.lock() {
                if let Some(x) = s.iter_mut().find(|x| x.0 == id) {
                    x.1 = img.map_or(Slot::Failed, |i| Slot::Ready(Arc::new(i)));
                }
            }
        }
        done();
    });
}

fn one(http: &WinHttp, dir: &std::path::Path, id: &str) -> Option<Img> {
    let file = dir.join(format!("{id}.png"));
    if let Some(i) = std::fs::read(&file).ok().and_then(|b| decode(&b)) {
        return Some(i);
    }
    let r = http.icon(find(id)?.1).ok()?;
    let img = if r.status == 200 { decode(&r.body) } else { None };
    if img.is_none() {
        log(&format!("иконка {id}: не картинка PNG (ответ {})", r.status));
        return None;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(file, &r.body);
    img
}
