//! Панель повторяет сам предмет: строки идут в том же порядке, что в игре.
//! Выбранная для поиска строка подсвечена, слева тир, справа оценка и поля «мин» и «макс».
//! Каждый кадр рисуется заново из состояния.

use super::coin;
use super::paint::*;
use crate::field::Edit;
use crate::eval::{num, Plan, Preset, Row, Sect, Shop, Target};
use crate::lot::{Lot, Part};
use crate::pack::Pack;
use crate::parse::{Item, Kind, Rarity};
use crate::price::{estimate_at, money, pretty, pretty_pair, Estimate, Liquidity, Market, BASIS};
use crate::settings::Channel;
use crate::trade::Found;
use std::time::Instant;

/// Ширина колонки предмета и всей панели вместе с полями.
const MAIN: f32 = 404.0;
const WIDE: f32 = 546.0;
/// Поле вокруг панели под тень.
pub const MARGIN: f32 = 12.0;

const BG: Color = Color(0x14161A, 0.975);
const CARD: Color = Color(0x1E2128, 1.0);
const CARD_HOT: Color = Color(0x292D37, 1.0);
const LINE: Color = Color(0x343A46, 1.0);
const TEXT: Color = Color(0xEDE9DF, 1.0);
const DIM: Color = Color(0x989DA9, 1.0);
const FAINT: Color = Color(0x656B78, 1.0);
const GOLD: Color = Color(0xE0AE4F, 1.0);
const GOOD: Color = Color(0x86C28B, 1.0);
const BAD: Color = Color(0xE08A74, 1.0);
const CORRUPT: Color = Color(0xE85A5A, 1.0);
/// Свойства предмета, руны, префиксы и суффиксы.
const MOD: Color = Color(0xAFB9EC, 1.0);
const RUNE: Color = Color(0x93C8C0, 1.0);
const PREFIX: Color = Color(0xE39A86, 1.0);
const SUFFIX: Color = Color(0x86B4E6, 1.0);

const fn font(size: f32, bold: bool) -> Font {
    Font { size, bold }
}
const F_ROW: Font = font(13.0, false);
const F_BOLD: Font = font(13.0, true);
const F_SMALL: Font = font(11.5, false);
const F_LABEL: Font = font(11.5, true);
const F_TINY: Font = font(10.0, false);
/// Итоги по вещи: крупнее любой другой строки предмета.
const F_SUM: Font = font(14.5, true);
const SUM_H: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    Drag,
    Close,
    Pin,
    /// Меню лиг.
    League,
    /// Общее меню (то же, что у значка в трее).
    Gear,
    Row(usize),
    /// Переключить минимум свободных слотов (1..=open) на пилюле.
    SlotMin(usize),
    Min(usize),
    Max(usize),
    Preset(Preset),
    Refresh,
    /// Искать мягче, чем отмечено: только по просьбе игрока.
    Similar,
    /// Искать и осквернённые, и обычные вещи.
    Any,
    /// Снять фильтр «Неопознан» и искать включая опознанные лоты.
    AnyUnid,
    /// Выбрать кандидата неопознанного уника из сетки.
    UnidChoose(usize),
    /// Открыть сетку выбора неопознанного уника («Не тот? Выбрать» / «← Другой»).
    UnidPick,
    /// Вернуться из сетки обратно к уже выбранной карточке без нового поиска.
    UnidBack,
    /// Искать неопознанный уник по базе без выбора конкретного имени.
    UnidRaw,
    /// Список: 0 — валюта цены, 1 — кто продаёт, 2 — когда выставлено.
    Pick(u8),
    /// Раскрыть лот.
    Lot(usize),
    Hidden,
    Web,
    More,
    /// Поставить новую версию программы.
    Update,
    /// Найти цены вещей ритуала, которых нет в базе.
    Prices,
    /// Показать или скрыть переключатель канала версии.
    ChannelBar,
    /// Переключить канал версии (Stable / Beta).
    Channel(Channel),
}

/// Поиск цен для списка ритуала, по кнопке под ним.
#[derive(Clone, Debug, PartialEq)]
pub enum Hunt {
    None,
    /// Сначала свежий файл сайта: он не тратит лимит trade2.
    Site,
    /// Найдено, всего.
    Trade(usize, usize),
    Fail(String),
}

#[derive(Clone, Debug)]
pub enum Approx {
    Map(crate::maps::MapEstimate),
    Unique(crate::uniq::UniqueEstimate),
}

impl Approx {
    pub fn trust(&self) -> u8 {
        match self {
            Self::Map(e) => e.trust,
            Self::Unique(e) => e.trust,
        }
    }

    pub fn card_height(&self) -> f32 {
        match self {
            Self::Map(_) => 78.0,
            Self::Unique(e) => {
                if e.roll_pct.is_some() || !e.chips.is_empty() {
                    96.0
                } else {
                    78.0
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum State {
    Idle,
    Busy,
    Done(Found, Option<Estimate>),
    /// Биржевой товар: цена за штуку в ex.
    Exchange(f32),
    /// Мгновенная примерная оценка карты или уникального предмета по данным сайта.
    Approx(Approx),
    Fail(String),
    /// Упёрлись в лимит trade2; сколько ждать, лежит в `Panel::limit`.
    Limit,
    /// Поисков подряд было много, следующий ждёт кнопку.
    Ask,
}

/// Кнопка «Показать ещё» под лотами.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum More {
    Ready,
    Busy,
    Failed,
}

/// Полоса о новой версии программы под заголовком.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fresh {
    None,
    Ready(crate::update::Version),
    Busy,
    Failed,
}

/// Состояние переключения канала версии (Stable / Beta).
#[derive(Clone, Debug, PartialEq)]
pub enum Switch {
    Idle,
    /// Целевой канал и скачивается ли он сейчас с GitHub.
    Busy(Channel, bool),
    Failed(Channel, String),
}

pub struct Panel {
    pub fresh: Fresh,
    pub channel: Channel,
    pub other_ready: bool,
    pub show_channels: bool,
    pub switching: Switch,
    pub item: Option<Item>,
    pub plan: Option<Plan>,
    pub state: State,
    /// Прошлые лоты: остаются на экране, пока идёт новый поиск.
    pub old: Option<Found>,
    pub more: More,
    pub gen: u32,
    /// Условия уже не те, по которым найдена цена: ждём кнопку.
    pub dirty: bool,
    /// Числа введены вручную и не совпадают ни с одним режимом.
    pub custom: bool,
    /// Условия последнего поиска, см. `terms`.
    pub asked: String,
    pub pinned: bool,
    /// Лотов не было, а игрок снова нажал «Обновить»: второй щелчок подтвердит повтор.
    pub again: Option<Instant>,
    /// Клавиша проверки, как в настройках: для подсказок.
    pub hotkey: String,
    pub shop: Shop,
    pub show_hidden: bool,
    /// Какой лот раскрыт.
    pub open: Option<usize>,
    pub league: String,
    /// Откуда взята важность аффиксов.
    pub note: String,
    /// Лимит trade2: раньше искать нельзя, позже — только по кнопке. Живёт дольше предмета.
    pub limit: Option<Instant>,
    /// Сколько секунд идёт поиск (вместе с ожиданием окна лимита).
    pub waited: u64,
    /// Сколько секунд идёт сам сетевой запрос (без паузы `Desk::pace`).
    pub net_waited: u64,
    /// До какого момента ждём короткое окно лимита (`Desk::pace`), прежде чем уйдёт HTTP-запрос.
    pub pace_until: Option<Instant>,
    pub scroll: f32,
    pub max_scroll: f32,
    /// Поле, которое сейчас правят.
    pub edit: Option<Edit>,
    pub hover: (f32, f32),
    pub hits: Vec<(Rect, Act)>,
    pub height: f32,
    pub message: Option<String>,
    /// Список предметов с экрана вместо одного предмета.
    pub scan: Option<Vec<crate::scan::Priced>>,
    /// Награды ритуала и пояснение, если цены не узнать.
    pub ritual: Option<Vec<crate::uniq::Reward>>,
    pub ritual_kind: crate::icons::Kind,
    /// Карточка «Неизведанные воды» («Слухи об острове»).
    pub waters: Option<crate::waters::PricedReport>,
    /// Контекст неопознанного уника (автовыбор / сетка «Выбрать предмет» / возврат назад).
    pub unid: Option<crate::unid::Picker>,
    /// Сколько разных вещей в нём без цены и что с их поиском.
    pub unpriced: usize,
    pub hunt: Hunt,
    /// Места вещей, которых нет в базе значков.
    pub strange: Vec<String>,
    pub now: u64,
}

/// Ширина набранного в поле. Точка и запятая одной ширины.
pub fn field_width(c: &mut Canvas, s: &str) -> f32 {
    if s.is_empty() { 0.0 } else { c.measure(s, F_SMALL, 1000.0, false).0 }
}

/// Где в поле начинается число: оно стоит посередине.
pub fn field_left(c: &mut Canvas, s: &str, b: Rect) -> f32 {
    b.x + (b.w - field_width(c, s)) / 2.0
}

impl Panel {
    pub fn new() -> Self {
        Panel {
            fresh: Fresh::None,
            channel: Channel::Stable,
            other_ready: false,
            show_channels: false,
            switching: Switch::Idle,
            item: None,
            plan: None,
            state: State::Idle,
            old: None,
            more: More::Ready,
            gen: 0,
            dirty: false,
            custom: false,
            asked: String::new(),
            pinned: false,
            again: None,
            hotkey: String::new(),
            shop: Shop::default(),
            show_hidden: false,
            open: None,
            league: String::new(),
            note: String::new(),
            limit: None,
            waited: 0,
            net_waited: 0,
            pace_until: None,
            scroll: 0.0,
            max_scroll: 0.0,
            edit: None,
            hover: (-1.0, -1.0),
            hits: vec![],
            height: 200.0,
            message: None,
            scan: None,
            ritual: None,
            ritual_kind: crate::icons::Kind::Ritual,
            waters: None,
            unid: None,
            unpriced: 0,
            hunt: Hunt::None,
            strange: vec![],
            now: 0,
        }
    }

    /// Открыта ли сейчас сетка выбора неопознанного уника.
    pub fn picking(&self) -> bool {
        self.unid.as_ref().is_some_and(|u| u.picking)
    }

    /// Валюте и другим простым вещам колонка полей не нужна.
    pub fn width(&self) -> f32 {
        if self.picking() {
            return MAIN;
        }
        let fields = self.plan.as_ref().is_some_and(|p| p.rows.iter().any(|r| r.value.is_some() || r.is_mod()));
        if fields { WIDE } else { MAIN }
    }

    pub fn at(&self, x: f32, y: f32) -> Act {
        self.hits.iter().rev().find(|h| h.0.has(x, y)).map_or(Act::None, |h| h.1)
    }

    /// Сколько секунд ещё держится лимит.
    pub fn wait(&self) -> u64 {
        self.limit.map_or(0, |t| t.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64)
    }

    /// Все условия поиска одной строкой: ровно то, что ушло бы на trade2.
    pub fn terms(&self) -> String {
        match (&self.plan, &self.item) {
            (Some(p), Some(it)) => p.query(it, &self.shop, 0).to_string(),
            _ => String::new(),
        }
    }

    /// Цена на экране найдена не по тем условиям, что отмечены сейчас.
    pub fn stale(&self) -> bool {
        // похожие вещи — не ответ на точный поиск, даже если строки те же
        let loose = matches!(&self.state, State::Done(f, _) if f.relaxed > 0) && self.plan.as_ref().is_some_and(|p| p.strict());
        loose || self.asked != self.terms()
    }

    pub fn done(&mut self, f: Found) {
        let now = if self.now > 0 { self.now } else { super::net::now() };
        let e = estimate_at(&f.list, f.total, f.relaxed, now);
        self.old = None;
        self.more = More::Ready;
        self.pace_until = None;
        self.net_waited = 0;
        self.state = State::Done(f, e);
        // условия могли поменять, пока шёл поиск
        self.dirty = self.stale();
    }

    fn pace_left(&self) -> u64 {
        self.pace_until
            .map_or(0, |t| t.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64)
    }

    fn hot(&self, r: Rect) -> bool {
        r.has(self.hover.0, self.hover.1)
    }

    fn hit(&mut self, r: Rect, a: Act) -> bool {
        self.hits.push((r, a));
        self.hot(r)
    }

    /// Рисует панель и возвращает высоту, которая нужна содержимому.
    pub fn draw(&mut self, c: &mut Canvas, market: &Market, quotes: &crate::uniq::Quotes, pack: &Pack, view_h: f32) -> f32 {
        self.hits.clear();
        let x0 = MARGIN;
        let width = self.width();
        let full = Rect::new(x0, MARGIN, width, view_h - 2.0 * MARGIN);
        c.backdrop(full, |c| {
            c.shadow(full, 10.0, MARGIN - 1.0, 0.5);
            c.fill(full, 10.0, BG);
        });
        let ru = self
            .item
            .as_ref()
            .map(|i| i.russian)
            .or_else(|| self.unid.as_ref().map(|u| u.raw.russian))
            .or_else(|| self.waters.as_ref().map(|w| w.report.russian))
            .unwrap_or(true);
        let t = |r: &'static str, e: &'static str| if ru { r } else { e };
        let mut y = MARGIN;

        // ---------------------------------------------------------- полоса окна
        let bar = Rect::new(x0, y, width, 30.0);
        self.hits.push((bar, Act::Drag));
        c.text("WraeScope", F_SMALL, Rect::new(x0 + 14.0, y, 68.0, 30.0), Align::Left, false, FAINT);
        let ch_name = self.channel.short();
        let cw = c.measure(ch_name, F_TINY, 80.0, false).0 + 12.0;
        let cr = Rect::new(x0 + 80.0, y + 6.0, cw, 18.0);
        let ch_hot = self.hit(cr, Act::ChannelBar);
        let ch_open = self.show_channels || !matches!(self.switching, Switch::Idle);
        let ch_accent = if self.channel == Channel::Beta { RUNE } else { GOLD };
        c.fill(cr, 4.0, if ch_open || ch_hot { Color(ch_accent.0, 0.22) } else { CARD });
        c.stroke(cr, 4.0, 1.0, if ch_open || ch_hot { ch_accent } else if self.channel == Channel::Beta { Color(RUNE.0, 0.55) } else { LINE });
        c.text(ch_name, F_TINY, cr, Align::Center, false, if ch_open || ch_hot { TEXT } else if self.channel == Channel::Beta { RUNE } else { DIM });
        let league = if self.league.is_empty() { t("лига не выбрана", "no league").to_string() } else { self.league.clone() };
        let lx = cr.x + cr.w + 6.0;
        let max_lw = (width - 96.0 - lx - 14.0).max(60.0);
        let lw = c.measure(&league, F_SMALL, max_lw, false).0.min(max_lw);
        let lr = Rect::new(lx, y + 3.0, lw + 14.0, 24.0);
        let hot = self.hit(lr, Act::League);
        c.text(&league, F_SMALL, lr, Align::Center, false, if hot { GOLD } else { DIM });
        c.line((lr.x + 7.0, lr.y + 20.0), (lr.x + 7.0 + lw, lr.y + 20.0), 1.0, if hot { GOLD } else { LINE });
        for (i, a) in [Act::Close, Act::Pin, Act::Gear].into_iter().enumerate() {
            let r = Rect::new(x0 + width - 32.0 - i as f32 * 28.0, y + 2.0, 26.0, 26.0);
            let hot = self.hit(r, a);
            if hot || (a == Act::Pin && self.pinned) {
                c.fill(r, 5.0, CARD_HOT);
            }
            let (cx, cy) = (r.x + 13.0, r.y + 13.0);
            let ink = if hot { TEXT } else { DIM };
            match a {
                Act::Close => {
                    c.line((cx - 4.0, cy - 4.0), (cx + 4.0, cy + 4.0), 1.4, ink);
                    c.line((cx + 4.0, cy - 4.0), (cx - 4.0, cy + 4.0), 1.4, ink);
                }
                Act::Pin => {
                    let ink = if self.pinned { GOLD } else { ink };
                    c.dot(cx, cy - 2.5, 3.8, ink);
                    c.line((cx, cy + 1.0), (cx, cy + 6.5), 1.4, ink);
                }
                _ => {
                    for (dy, k) in [(-4.0, 2.0), (0.0, -2.0), (4.0, 1.0)] {
                        c.line((cx - 5.5, cy + dy), (cx + 5.5, cy + dy), 1.2, ink);
                        c.dot(cx + k, cy + dy, 1.9, ink);
                    }
                }
            }
        }
        y += 30.0;

        // ---------------------------------------------------------- переключатель канала версии
        if ch_open {
            y = self.channel_box(c, x0, y, width, ru);
        }

        // ---------------------------------------------------------- новая версия программы
        if self.fresh != Fresh::None {
            let r = Rect::new(x0 + 10.0, y, width - 20.0, 26.0);
            let hot = self.fresh != Fresh::Busy && self.hit(r, Act::Update);
            c.fill(r, 7.0, Color(0xE0AE4F, if hot { 0.34 } else { 0.2 }));
            let s = match self.fresh {
                Fresh::Ready(v) => format!("{} ({}) {} {}", t("Обновить WraeScope", "Update WraeScope"), self.channel.short(), t("до", "to"), crate::update::show(v)),
                Fresh::Busy => t("Обновляю, программа перезапустится сама…", "Updating, the program will restart itself…").into(),
                _ => t("Обновить не удалось. Повторить", "Update failed. Retry").to_string(),
            };
            c.text(&s, F_BOLD, r, Align::Center, false, TEXT);
            y += 26.0 + 6.0;
        }

        // ---------------------------------------------------------- название: база крупно, щелчок включает её в поиск
        let plate = Rect::new(x0 + 10.0, y, width - 20.0, 36.0);
        c.fill(plate, 7.0, CARD);
        if self.picking() {
            let (base_name, tint, can_back) = {
                let u = self.unid.as_ref().unwrap();
                (u.raw.base.clone(), rarity_color(&u.raw), u.origin != crate::unid::Origin::Pending && self.item.is_some())
            };
            if can_back {
                let back = Rect::new(plate.x + 6.0, plate.y + 5.0, 68.0, 26.0);
                let hot = self.hit(back, Act::UnidBack);
                c.fill(back, 5.0, if hot { CARD_HOT } else { Color(BG.0, 0.7) });
                c.stroke(back, 5.0, 1.0, if hot { GOLD } else { LINE });
                c.text(t("← Назад", "← Back"), F_SMALL, back, Align::Center, false, if hot { TEXT } else { DIM });
                let title = format!("{base_name}  ·  {}", t("Выбрать", "Pick"));
                let tr = Rect::new(back.x + back.w + 8.0, plate.y, plate.w - back.w - 22.0, plate.h);
                c.text(&title, font(15.0, true), tr, Align::Left, false, tint);
            } else {
                let title = format!("{base_name}  ·  {}", t("Выбрать предмет", "Select item"));
                c.text(&title, font(15.5, true), plate.inset(6.0), Align::Center, false, tint);
            }
        } else {
            let (name, tint) = match &self.item {
                Some(i) if i.rarity == Rarity::Unique && i.name != i.base => (format!("{}  ·  {}", i.name, i.base), rarity_color(i)),
                Some(i) => (i.base.clone(), rarity_color(i)),
                None if self.ritual.is_some() => match self.ritual_kind {
                    crate::icons::Kind::Ritual => (t("Награды ритуала", "Ritual rewards").to_string(), TEXT),
                    crate::icons::Kind::Vendor => (t("Торговец униками", "Unique vendor").to_string(), TEXT),
                },
                None if self.scan.is_some() => (t("Награды экспедиции", "Expedition rewards").to_string(), TEXT),
                None if self.waters.is_some() => (t("Неизведанные воды", "Uncharted Waters").to_string(), TEXT),
                None if ch_open => (format!("WraeScope  ·  {}", crate::update::named_channel(self.channel)), TEXT),
                None => (t("Предмет не прочитан", "Item not read").to_string(), TEXT),
            };
            let base = self.plan.as_ref().and_then(|p| p.rows.iter().position(|r| r.target == Target::Base).map(|i| (i, p.rows[i].on, p.category.is_some())));
            let f_name = font(17.0, true);
            let nw = c.measure(&name, f_name, plate.w - 20.0, false).0.min(plate.w - 20.0);
            if let Some((i, on, choose)) = base {
                let hot = choose && self.hit(plate, Act::Row(i));
                if on {
                    c.fill(Rect::new(plate.x + (plate.w - nw) / 2.0 - 8.0, plate.y + 5.0, nw + 16.0, 26.0), 5.0, Color(0xE0AE4F, 0.2));
                } else if hot {
                    c.fill(plate, 7.0, CARD_HOT);
                }
            }
            c.text(&name, f_name, plate, Align::Center, false, tint);
        }
        y += 36.0 + 6.0;

        // ---------------------------------------------------------- полоса возврата для неопознанного уника (над скроллом)
        if !self.picking() && self.unid.is_some() {
            y = self.unid_bar(c, x0, y, width, ru);
        }

        // ---------------------------------------------------------- всё остальное прокручивается
        let bottom = MARGIN + full.h - 8.0;
        let body = Rect::new(x0, y, width, (bottom - y).max(0.0));
        c.clip(body);
        let from = self.hits.len();
        let top = y - self.scroll;
        let mut y = top;
        let mut pinned = None;
        if self.picking() {
            y = self.unid_grid(c, market, quotes, x0, y, width, ru);
        } else {
            if let Some(m) = self.message.clone() {
                let h = c.measure(&m, F_ROW, width - 40.0, true).1;
                c.text(&m, F_ROW, Rect::new(x0 + 20.0, y + 6.0, width - 40.0, h), Align::Center, true, DIM);
                y += h + 16.0;
            }
            if let Some(list) = self.scan.clone().filter(|l| !l.is_empty()) {
                y = scan_rows(c, &list, market, x0, y, width);
                y = self.hunt_button(c, x0, y, width, ru);
            }
            if let Some(list) = self.ritual.take() {
                y = ritual_rows(c, &list, &self.strange, market, x0, y, width);
                self.ritual = Some(list);
                y = self.hunt_button(c, x0, y, width, ru);
            }
            if let Some(w) = self.waters.take() {
                y = waters_rows(c, &w, market, x0, y, width);
                self.waters = Some(w);
                y = self.hunt_button(c, x0, y, width, ru);
            }
            if let Some(plan) = self.plan.clone() {
                y = self.item_rows(c, &plan, x0, y, ru);
                if plan.category.is_some() && plan.rows.iter().any(|r| r.is_mod() || r.sect == Sect::Props) {
                    y = self.presets(c, &plan, x0, y, ru);
                }
            }
            if self.item.is_some() {
                // не помещается на экране — кнопка и цена стоят внизу окна, а строки прокручиваются над ними
                let h = self.foot_height();
                if y + h > bottom + 0.5 && h < body.h * 0.7 {
                    pinned = Some(bottom - h);
                    y += h;
                } else {
                    y = self.foot(c, market, x0, y, width, ru);
                }
                if self.plan.as_ref().is_some_and(|p| p.searchable()) {
                    y = self.market_bar(c, x0, y, width, ru);
                    let (found, fresh) = match (&self.state, &self.old) {
                        (State::Done(f, _), _) => (Some(f.clone()), !self.dirty),
                        (State::Busy | State::Limit | State::Ask, Some(f)) => (Some(f.clone()), false),
                        _ => (None, true),
                    };
                    if let Some(f) = found {
                        y = self.table(c, pack, &f, x0, y, width, ru, fresh);
                    }
                }
            }
        }
        let content = y - top;
        if let Some(y) = pinned {
            c.fill(Rect::new(x0 + 1.0, y - 7.0, width - 8.0, bottom - y + 7.0), 0.0, Color(BG.0, 1.0));
            c.line((x0 + 10.0, y - 7.0), (x0 + width - 10.0, y - 7.0), 1.0, LINE);
        }
        c.unclip();
        // прокрученное под шапку не должно ловить нажатия
        for h in &mut self.hits[from..] {
            let (a, b) = (h.0.y.max(body.y), (h.0.y + h.0.h).min(pinned.map_or(body.y + body.h, |y| y - 7.0)));
            h.0.y = a;
            h.0.h = (b - a).max(0.0);
        }
        if let Some(y) = pinned {
            self.foot(c, market, x0, y, width, ru);
        }
        self.max_scroll = (content - body.h).max(0.0);
        if self.max_scroll > 1.0 {
            let th = (body.h * body.h / content).max(28.0);
            let ty = body.y + (body.h - th) * (self.scroll / self.max_scroll).min(1.0);
            c.fill(Rect::new(x0 + width - 6.0, ty, 3.0, th), 1.5, Color(0x4A505E, 1.0));
        }
        c.stroke(full, 10.0, 1.0, LINE);
        content + body.y + 8.0 + MARGIN
    }

    fn channel_box(&mut self, c: &mut Canvas, x0: f32, y: f32, width: f32, ru: bool) -> f32 {
        let t = |r: &'static str, e: &'static str| if ru { r } else { e };
        let other = self.channel.other();
        let busy = matches!(self.switching, Switch::Busy(..));
        let (status, s_col) = match &self.switching {
            Switch::Busy(ch, true) => (
                if ru { format!("Скачиваю {} (~2 МБ) с GitHub и проверяю…", ch.short()) } else { format!("Downloading {} (~2 MB) from GitHub…", ch.short()) },
                GOLD,
            ),
            Switch::Busy(ch, false) => (
                if ru { format!("Переключаю на {}…", ch.short()) } else { format!("Switching to {}…", ch.short()) },
                GOLD,
            ),
            Switch::Failed(ch, e) => (format!("{}: {e}", ch.short()), BAD),
            Switch::Idle if self.other_ready => (format!("{}: {}", other.short(), t("скачана — переключится сразу", "downloaded — switches immediately")), GOOD),
            Switch::Idle => (format!("{}: {}", other.short(), t("будет скачана (~2 МБ)", "will be downloaded (~2 MB)")), DIM),
        };
        let inner_w = width - 20.0;
        let sh = c.measure(&status, F_SMALL, inner_w - 20.0, true).1.max(16.0);
        let box_h = 35.0 + sh + 6.0;
        let box_r = Rect::new(x0 + 10.0, y, inner_w, box_h);
        c.fill(box_r, 7.0, CARD);
        c.stroke(box_r, 7.0, 1.0, LINE);
        let bw = (inner_w - 18.0) / 2.0;
        for (idx, ch) in [Channel::Stable, Channel::Beta].into_iter().enumerate() {
            let br = Rect::new(box_r.x + 6.0 + idx as f32 * (bw + 6.0), y + 6.0, bw, 24.0);
            let active = self.channel == ch;
            let hot = !busy && !active && self.hit(br, Act::Channel(ch));
            let accent = if ch == Channel::Beta { RUNE } else { GOLD };
            if active {
                c.fill(br, 5.0, Color(accent.0, 0.22));
                c.stroke(br, 5.0, 1.0, Color(accent.0, 0.7));
            } else if hot {
                c.fill(br, 5.0, CARD_HOT);
                c.stroke(br, 5.0, 1.0, FAINT);
            } else {
                c.stroke(br, 5.0, 1.0, LINE);
            }
            let (dx, dy) = (br.x + 11.0, br.y + 12.0);
            c.dot(dx, dy, 4.8, if active { accent } else if hot { TEXT } else { FAINT });
            c.dot(dx, dy, 3.6, Color(if active { CARD.0 } else { BG.0 }, 1.0));
            if active {
                c.dot(dx, dy, 2.1, accent);
            }
            let label = ch.title(ru);
            let lf = if c.measure(label, F_SMALL, 500.0, false).0 > bw - 22.0 { F_TINY } else { F_SMALL };
            c.text(label, lf, Rect::new(br.x + 19.0, br.y, br.w - 22.0, br.h), Align::Left, false, if active || hot { TEXT } else { DIM });
        }
        c.text(&status, F_SMALL, Rect::new(box_r.x + 10.0, y + 33.0, inner_w - 20.0, sh), Align::Center, true, s_col);
        y + box_h + 6.0
    }

    /// Закреплённая под шапкой полоса для неопознанного уника: статус и возврат к выбору в 1 клик.
    fn unid_bar(&mut self, c: &mut Canvas, x0: f32, y: f32, width: f32, ru: bool) -> f32 {
        use crate::unid::Origin;
        let t = |r: &'static str, e: &'static str| if ru { r } else { e };
        let Some(u) = self.unid.as_ref() else { return y };
        let n = u.candidates.len();
        let origin = u.origin;
        let chosen_info = u.chosen_candidate().map(|cand| (cand.en.clone(), cand.base_en.clone(), cand.preview.clone()));
        let single_name = u.candidates.first().map(|c| c.display_name(ru).to_string()).unwrap_or_default();

        let bar = Rect::new(x0 + 10.0, y, width - 20.0, 28.0);
        c.fill(bar, 6.0, CARD);
        c.stroke(bar, 6.0, 1.0, if origin == Origin::Auto { Color(RUNE.0, 0.55) } else { LINE });

        let (btn_lbl, btn_act): (String, Act) = match (origin, n) {
            (Origin::Auto, _) if n >= 2 => (format!("{} ({n})", t("Не тот? Выбрать", "Wrong? Pick")), Act::UnidPick),
            (Origin::Manual, _) if n >= 2 => (format!("{} ({n})", t("← Другой", "← Change")), Act::UnidPick),
            (Origin::RawBase, _) if n >= 2 => (format!("{} ({n})", t("Выбрать предмет", "Pick item")), Act::UnidPick),
            (Origin::Single, _) => (t("По базе", "By base").into(), Act::UnidRaw),
            (Origin::RawBase, _) => (format!("{} {single_name}", t("Вернуть", "Use")), Act::UnidChoose(0)),
            _ => (format!("{} ({n})", t("Выбрать", "Pick")), Act::UnidPick),
        };
        let bw = (c.measure(&btn_lbl, F_SMALL, 190.0, false).0 + 16.0).clamp(64.0, (bar.w * 0.52).max(90.0));
        let br = Rect::new(bar.x + bar.w - bw - 4.0, bar.y + 3.0, bw, 22.0);
        let hot = self.hit(br, btn_act);
        c.fill(br, 5.0, if hot { CARD_HOT } else { Color(BG.0, 0.65) });
        c.stroke(br, 5.0, 1.0, if hot { GOLD } else { LINE });
        c.text(&btn_lbl, F_SMALL, br, Align::Center, false, if hot { TEXT } else { DIM });

        let mut lx = bar.x + 8.0;
        if matches!(origin, Origin::Auto | Origin::Manual) {
            if let Some((en, base_en, prev)) = chosen_info {
                let ir = Rect::new(lx, bar.y + 4.0, 20.0, 20.0);
                super::art::draw_or(c, super::art::unique_icon_path(&en, &base_en), prev.as_deref(), ir, 1.0);
                lx += 25.0;
            }
        } else if origin == Origin::Single {
            c.dot(lx + 4.0, bar.y + 14.0, 3.0, RUNE);
            lx += 13.0;
        }
        let status = match origin {
            Origin::Auto => t("По иконке", "Auto-detected"),
            Origin::Manual => t("Выбран вручную", "Selected"),
            Origin::Single => t("Неопознан · единств. на базе", "Unidentified · unique base"),
            Origin::RawBase => t("Поиск по базе", "Base search"),
            Origin::Pending => t("Неопознан", "Unidentified"),
        };
        let sw = (br.x - lx - 6.0).max(40.0);
        c.text(status, F_SMALL, Rect::new(lx, bar.y, sw, bar.h), Align::Left, false, if origin == Origin::Auto { RUNE } else { DIM });
        y + 28.0 + 6.0
    }

    /// Сетка «Выбрать предмет» для неопознанного уника (2 или 3 колонки, мгновенные иконки + цены из `Quotes`).
    fn unid_grid(&mut self, c: &mut Canvas, market: &Market, quotes: &crate::uniq::Quotes, x0: f32, mut y: f32, width: f32, ru: bool) -> f32 {
        use crate::unid::Origin;
        let t = |r: &'static str, e: &'static str| if ru { r } else { e };
        let Some(u) = self.unid.clone() else { return y };

        let hint = if u.origin == Origin::Auto {
            t("Определено по иконке — выбери другой, если ошибка", "Auto-detected — pick another if wrong")
        } else if u.visual_ranked {
            t("Не удалось точно определить — самые похожие сверху", "Could not detect reliably — closest matches first")
        } else {
            t("Неопознанный предмет — выбери нужный вариант", "Unidentified unique — pick the matching item")
        };
        let hh = c.measure(hint, F_SMALL, width - 28.0, true).1.max(16.0);
        c.text(hint, F_SMALL, Rect::new(x0 + 14.0, y + 2.0, width - 28.0, hh), Align::Center, true, DIM);
        y += hh + 8.0;

        let cols = if u.candidates.len() <= 4 { 2 } else { 3 };
        let gap = 8.0;
        let inner_w = width - 20.0;
        let card_w = (inner_w - gap * (cols - 1) as f32) / cols as f32;

        let (league, now) = (self.league.clone(), self.now);
        let fmt_quote = |cand: &crate::unid::Candidate| -> (String, Color) {
            if cand.en == "Grand Spectrum" {
                return (u.raw.base.clone(), FAINT);
            }
            let Some(q) = quotes.get(&league, &cand.en, now).filter(|q| q.low > 0.0) else {
                return (u.raw.base.clone(), FAINT);
            };
            let snap_div = q.v2.as_ref().map_or(0.0, |v| v.snap_div);
            let live_ok = market.league == league && market.divine > 0.0;
            let scale_ok = snap_div > 0.0 && live_ok && (market.divine / snap_div) > 0.15;
            let scale = |x: f32| -> f32 {
                if scale_ok { crate::maps::div_ramp(x as f64, snap_div as f64, market.divine as f64) as f32 } else { x }
            };
            let div = if !scale_ok && snap_div > 0.0 {
                snap_div
            } else if live_ok {
                market.divine
            } else {
                snap_div
            };
            let low = scale(q.low);
            let high = scale(q.high.max(q.low)).max(low);
            let fmt_one = |ex: f32| {
                let (v, unit) = pretty(ex, div);
                format!("{v} {}", coin::short(unit))
            };
            let text = if q.varied || q.draft || cand.en == "Megalomaniac" || crate::unid::is_lottery_name(&cand.en, &u.raw.category) {
                format!("{} {}", t("от", "from"), fmt_one(low))
            } else if high > low * 1.3 {
                let ((lo, lu), (hi, hu)) = pretty_pair(low, high, div);
                if (&lo, lu) == (&hi, hu) {
                    format!("≈ {lo} {}", coin::short(lu))
                } else if lu == hu {
                    format!("{lo}–{hi} {}", coin::short(hu))
                } else {
                    format!("{lo} {}–{hi} {}", coin::short(lu), coin::short(hu))
                }
            } else {
                format!("≈ {}", fmt_one(low))
            };
            let expensive = low >= 50.0 || (div > 0.0 && low >= div * 0.25);
            (text, if expensive { GOLD } else { DIM })
        };

        for row_start in (0..u.candidates.len()).step_by(cols) {
            let row_end = (row_start + cols).min(u.candidates.len());
            let mut row_metrics: Vec<(Font, f32)> = Vec::with_capacity(row_end - row_start);
            let mut max_name_h = 18.0f32;
            for cand in &u.candidates[row_start..row_end] {
                let nm = cand.display_name(ru);
                let h_sm = c.measure(nm, F_SMALL, card_w - 10.0, true).1;
                let (f, h) = if h_sm > 32.0 {
                    (F_TINY, c.measure(nm, F_TINY, card_w - 10.0, true).1)
                } else {
                    (F_SMALL, h_sm)
                };
                max_name_h = max_name_h.max(h);
                row_metrics.push((f, h));
            }
            let row_h = 8.0 + 42.0 + 5.0 + max_name_h + 4.0 + 15.0 + 6.0;

            for (col, idx) in (row_start..row_end).enumerate() {
                let cand = &u.candidates[idx];
                let (nf, nh) = row_metrics[col];
                let cr = Rect::new(x0 + 10.0 + col as f32 * (card_w + gap), y, card_w, row_h);
                let hot = self.hit(cr, Act::UnidChoose(idx));
                let is_cur = u.chosen == Some(idx) && u.origin != Origin::RawBase;
                let is_auto = u.auto_idx == Some(idx);

                c.fill(cr, 7.0, if hot { CARD_HOT } else if is_cur { Color(RUNE.0, 0.14) } else { CARD });
                c.stroke(cr, 7.0, 1.0, if hot { GOLD } else if is_cur { RUNE } else { LINE });

                if is_cur || is_auto {
                    let badge = if is_cur { t("выбран", "active") } else { t("авто", "auto") };
                    let bw = c.measure(badge, F_TINY, 56.0, false).0 + 8.0;
                    let br = Rect::new(cr.x + cr.w - bw - 4.0, cr.y + 4.0, bw, 14.0);
                    c.fill(br, 3.0, Color(RUNE.0, 0.22));
                    c.text(badge, F_TINY, br, Align::Center, false, RUNE);
                }

                let ir = Rect::new(cr.x + (cr.w - 42.0) / 2.0, cr.y + 8.0, 42.0, 42.0);
                super::art::draw_or(c, super::art::unique_icon_path(&cand.en, &cand.base_en), cand.preview.as_deref(), ir, 1.0);

                let ny = cr.y + 55.0 + (max_name_h - nh) * 0.5;
                c.text(cand.display_name(ru), nf, Rect::new(cr.x + 5.0, ny, cr.w - 10.0, nh + 2.0), Align::Center, true, TEXT);

                let (sub, sub_col) = fmt_quote(cand);
                c.text(&sub, F_TINY, Rect::new(cr.x + 5.0, cr.y + row_h - 20.0, cr.w - 10.0, 15.0), Align::Center, false, sub_col);
            }
            y += row_h + gap;
        }

        let raw_lbl = if ru {
            format!("Искать по базе «{}» без выбора", u.raw.base)
        } else {
            format!("Search by \"{}\" base without picking", u.raw.base)
        };
        let rr = Rect::new(x0 + 20.0, y + 2.0, width - 40.0, 26.0);
        let hot = self.hit(rr, Act::UnidRaw);
        if hot {
            c.fill(rr, 5.0, CARD_HOT);
        }
        c.text(&raw_lbl, F_SMALL, rr, Align::Center, false, if hot { TEXT } else { DIM });
        y + 32.0
    }

    // ------------------------------------------------------------------ предмет
    fn item_rows(&mut self, c: &mut Canvas, plan: &Plan, x0: f32, mut y: f32, ru: bool) -> f32 {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        // какие части предмета отделены чертой
        let group = |s: Sect| match s {
            Sect::Base | Sect::Info => 0,
            Sect::Sockets => 1,
            Sect::Props => 2,
            Sect::Rune => 3,
            Sect::Skill => 4,
            Sect::Implicit => 5,
            Sect::Prefix | Sect::Suffix | Sect::Other | Sect::Slots => 6,
            Sect::Total => 7,
            Sect::State => 8,
        };
        let mut last: Option<Sect> = None;
        let mut after = false; // только что была плашка итогов
        let mut heads = false;
        let mut slots_drawn = false;
        let mut seen_mods: Vec<u16> = vec![];
        let mut sums = plan.rows.iter().filter(|r| r.is_sum() && !r.hidden).count();
        for (i, r) in plan.rows.iter().enumerate() {
            if r.target == Target::Base || r.hidden {
                continue;
            }
            if r.sect == Sect::Slots {
                if !slots_drawn {
                    slots_drawn = true;
                    if let Some(l) = last {
                        if group(l) != group(Sect::Slots) {
                            y += 4.0;
                            let m = x0 + MAIN / 2.0;
                            c.line((m - 70.0, y), (m + 70.0, y), 1.0, Color(0xE0AE4F, 0.28));
                            y += 4.0;
                        } else {
                            y += 5.0; // мягкий отступ сразу под префиксами и суффиксами
                        }
                    }
                    y = self.slots_strip(c, plan, x0, y, ru);
                    last = Some(Sect::Slots);
                }
                continue;
            }
            if r.is_sum() && sums > 0 {
                // итоги по вещи лежат на своей плашке во всю ширину: по ним ищут чаще, чем по частям над ними
                let b = Rect::new(x0 + 10.0, y + 7.0, WIDE - 20.0, sums as f32 * SUM_H + 8.0);
                c.fill(b, 7.0, Color(0x23272F, 1.0));
                c.stroke(b, 7.0, 1.0, Color(GOLD.0, 0.35));
                c.fill(Rect::new(b.x, b.y + 7.0, 3.0, b.h - 14.0), 1.5, GOLD);
                y = b.y + 4.0;
                sums = 0;
                after = true;
            } else if after && !r.is_sum() {
                y += 9.0;
                after = false;
            } else if let Some(l) = last {
                if group(l) != group(r.sect) {
                    y += 4.0;
                    let m = x0 + MAIN / 2.0;
                    c.line((m - 70.0, y), (m + 70.0, y), 1.0, Color(0xE0AE4F, 0.28));
                    y += 4.0;
                } else if l != r.sect {
                    y += 4.0; // граница между префиксами и суффиксами
                }
            }
            if !heads && matches!(r.sect, Sect::Props | Sect::Prefix | Sect::Suffix | Sect::Other) {
                heads = true;
                c.text(t("тир", "tier"), F_TINY, Rect::new(x0 + 8.0, y - 13.0, 34.0, 14.0), Align::Center, false, FAINT);
                c.text(t("оценка", "score"), F_TINY, Rect::new(x0 + MAIN - 48.0, y - 13.0, 42.0, 14.0), Align::Center, false, FAINT);
            }
            last = Some(r.sect);
            let cont = r.mod_id != 0 && seen_mods.contains(&r.mod_id);
            if r.mod_id != 0 && !cont {
                seen_mods.push(r.mod_id);
            }
            y = self.row(c, r, i, x0, y, ru, cont);
        }
        if after {
            y += 6.0;
        }
        let unknown: Vec<&Row> = plan.rows.iter().filter(|r| r.hidden).collect();
        if !unknown.is_empty() {
            let r = Rect::new(x0 + 60.0, y + 2.0, MAIN - 120.0, 20.0);
            let hot = self.hit(r, Act::Hidden);
            let s = if self.show_hidden { t("Свернуть", "Collapse").into() } else { format!("{} {}", t("Показать нераспознанные:", "Show unrecognised:"), unknown.len()) };
            c.text(&s, F_SMALL, r, Align::Center, false, if hot { TEXT } else { FAINT });
            y += 22.0;
            if self.show_hidden {
                for r in unknown {
                    let h = c.measure(&r.text, F_ROW, MAIN - 100.0, true).1 + 4.0;
                    c.text(&r.text, F_ROW, Rect::new(x0 + 50.0, y, MAIN - 100.0, h), Align::Center, true, FAINT);
                    y += h;
                }
            }
        }
        let sum = plan.rows.iter().any(|r| r.merged);
        let note = match (sum, self.note.is_empty()) {
            (true, false) => format!("{}  ·  {}", t("∑ уже учтено в сумме", "∑ already in totals"), self.note),
            (true, true) => t("∑ уже учтено в сумме", "∑ already in totals").to_string(),
            _ => self.note.clone(),
        };
        if !note.is_empty() {
            c.text(&note, F_TINY, Rect::new(x0 + 8.0, y + 3.0, MAIN - 16.0, 14.0), Align::Center, false, FAINT);
            y += 17.0;
        }
        y + 4.0
    }

    /// Одна компактная кнопка свободных аффиксов под префиксами и суффиксами (23 px, и 0 px если всё заполнено).
    fn slots_strip(&mut self, c: &mut Canvas, plan: &Plan, x0: f32, y: f32, ru: bool) -> f32 {
        let Some((i, r)) = plan.rows.iter().enumerate().find(|(_, r)| r.sect == Sect::Slots) else { return y };
        let Some(sl) = plan.slots else { return y };
        const H: f32 = 23.0;
        let rect = Rect::new(x0 + 14.0, y, MAIN - 28.0, H);
        let open = r.value.unwrap_or(1.0).round().max(1.0) as u8;
        let min = r.min.unwrap_or(open as f32).round().clamp(1.0, open as f32) as u8;
        let chip = r.on && open >= 2;
        let (hot_body, hot_chip, text_r) = if chip {
            let chip_w = 38.0;
            let body_r = Rect::new(rect.x, rect.y, rect.w - chip_w, rect.h);
            let chip_r = Rect::new(rect.x + rect.w - chip_w, rect.y, chip_w, rect.h);
            let hb = self.hit(body_r, Act::Row(i));
            let hc = self.hit(chip_r, Act::SlotMin(i));
            c.fill(rect, 5.0, Color(GOLD.0, if hb { 0.30 } else { 0.20 }));
            if hc {
                c.fill(chip_r, 4.0, Color(GOLD.0, 0.22));
            }
            c.stroke(rect, 5.0, 1.0, Color(GOLD.0, if hb || hc { 0.80 } else { 0.55 }));
            c.line((chip_r.x, rect.y + 4.0), (chip_r.x, rect.y + rect.h - 4.0), 1.0, Color(GOLD.0, 0.45));
            c.text(&format!("≥{min}"), F_LABEL, chip_r, Align::Center, false, if hc { TEXT } else { GOLD });
            (hb, hc, Rect::new(rect.x + 10.0, rect.y, body_r.w - 20.0, rect.h))
        } else {
            let hot = self.hit(rect, Act::Row(i));
            if r.on {
                c.fill(rect, 5.0, Color(GOLD.0, if hot { 0.30 } else { 0.20 }));
                c.stroke(rect, 5.0, 1.0, Color(GOLD.0, if hot { 0.80 } else { 0.55 }));
                let min_r = Rect::new(rect.x + rect.w - 34.0, rect.y, 28.0, rect.h);
                c.text(&format!("≥{min}"), F_LABEL, min_r, Align::Center, false, GOLD);
                (hot, false, Rect::new(rect.x + 10.0, rect.y, rect.w - 46.0, rect.h))
            } else {
                c.fill(rect, 5.0, if hot { CARD_HOT } else { Color(CARD.0, 0.75) });
                c.stroke(rect, 5.0, 1.0, if hot { FAINT } else { Color(LINE.0, 0.75) });
                (hot, false, Rect::new(rect.x + 10.0, rect.y, rect.w - 20.0, rect.h))
            }
        };
        let label = if r.on {
            if ru { "Свободные аффиксы".to_string() } else { "Open affixes".to_string() }
        } else if ru {
            format!("+{open} своб. {}", ru_open_affix(open))
        } else {
            format!("+{open} open {}", if open == 1 { "affix" } else { "affixes" })
        };
        let split_p = format!("P {}/{}", sl.used_p, sl.max_p);
        let split_s = format!("S {}/{}", sl.used_s, sl.max_s);
        let ink = if r.on || hot_body || hot_chip { TEXT } else { DIM };
        let lw = c.measure(&label, F_SMALL, 500.0, false).0;
        let sw = c.measure("  ·  ", F_TINY, 60.0, false).0;
        let pw = c.measure(&split_p, F_TINY, 60.0, false).0;
        let tw = c.measure(&split_s, F_TINY, 60.0, false).0;
        let dot_w = c.measure(" · ", F_TINY, 40.0, false).0;
        let total = lw + sw + pw + dot_w + tw;
        let sx = text_r.x + ((text_r.w - total) / 2.0).max(0.0);
        let alpha = if r.on { 0.85 } else { 0.55 };
        c.text(&label, F_SMALL, Rect::new(sx, rect.y, lw + 4.0, rect.h), Align::Left, false, ink);
        let mut x = sx + lw;
        c.text("  ·  ", F_TINY, Rect::new(x, rect.y, sw + 2.0, rect.h), Align::Left, false, FAINT);
        x += sw;
        c.text(&split_p, F_TINY, Rect::new(x, rect.y, pw + 2.0, rect.h), Align::Left, false, Color(PREFIX.0, alpha));
        x += pw;
        c.text(" · ", F_TINY, Rect::new(x, rect.y, dot_w + 2.0, rect.h), Align::Left, false, FAINT);
        x += dot_w;
        c.text(&split_s, F_TINY, Rect::new(x, rect.y, tw + 4.0, rect.h), Align::Left, false, Color(SUFFIX.0, alpha));
        y + H + 3.0
    }

    fn row(&mut self, c: &mut Canvas, r: &Row, i: usize, x0: f32, y: f32, ru: bool, cont: bool) -> f32 {
        // «Осквернён» и «Неопознан» видно сразу, а рядом написано, что при этом ищется
        let stained = r.target == Target::Corrupted && self.item.as_ref().is_some_and(|i| i.corrupted);
        let unid_row = r.target == Target::Unidentified && self.item.as_ref().is_some_and(|i| i.unidentified);
        let said = if stained {
            Some(Row {
                text: format!("{}:", r.text),
                val: match (r.on, ru) {
                    (false, true) => "искать любые",
                    (true, true) => "только осквернённые",
                    (false, _) => "search any",
                    _ => "corrupted only",
                }
                .into(),
                ..r.clone()
            })
        } else if unid_row {
            Some(Row {
                text: format!("{}:", r.text),
                val: match (r.on, ru) {
                    (false, true) => "искать любые",
                    (true, true) => "только неопознанные",
                    (false, _) => "search any",
                    _ => "unidentified only",
                }
                .into(),
                ..r.clone()
            })
        } else {
            None
        };
        let r = said.as_ref().unwrap_or(r);
        let known = r.target != Target::Unknown;
        let (tx, tw) = (x0 + 44.0, MAIN - 94.0);
        let line = if r.val.is_empty() { r.text.clone() } else { format!("{} {}", r.text, r.val) };
        // Итоги крупно, строки, которые в них уже вошли, мельче и тише остальных
        let quiet = r.merged && !r.on;
        let (f_row, f_val) = if r.is_sum() { (F_SUM, F_SUM) } else if quiet { (F_SMALL, F_LABEL) } else { (F_ROW, F_BOLD) };
        let (mw, mh) = c.measure(&line, f_row, tw, true);
        let h = if r.is_sum() { SUM_H } else { (mh + 4.0).max(if quiet { 19.0 } else { 21.0 }) };
        let area = Rect::new(x0 + 6.0, y, MAIN - 12.0, h);
        let hot = known && self.hit(area, Act::Row(i));
        // выбранная строка подсвечена ровно по тексту
        let w = mw.min(tw) + 14.0;
        let mark = Rect::new(tx + (tw - w) / 2.0, y + 0.5, w, h - 1.0);
        if r.on {
            c.fill(mark, 4.0, Color(0xE0AE4F, if hot { 0.32 } else { 0.22 }));
        } else if hot {
            c.fill(mark, 4.0, Color(0xFFFFFF, 0.07));
        }
        if self.weak() == Some(i) {
            c.stroke(mark, 4.0, 1.5, RUNE);
        }
        if stained {
            c.stroke(mark, 4.0, 1.0, Color(BAD.0, 0.6));
        } else if unid_row {
            c.stroke(mark, 4.0, 1.0, Color(RUNE.0, 0.6));
        }
        let own = match r.sect {
            Sect::State if stained => BAD,
            Sect::Rune => RUNE,
            Sect::Info | Sect::Sockets | Sect::Props | Sect::Total | Sect::State => DIM,
            _ => MOD,
        };
        let ink = if stained { BAD } else if r.on || r.is_sum() { TEXT } else if r.merged { Color(own.0, 0.5) } else { Color(own.0, 0.85) };
        if r.val.is_empty() {
            c.text(&r.text, f_row, Rect::new(tx, y, tw, h), Align::Center, true, ink);
        } else {
            let a = c.measure(&r.text, f_row, tw, false).0 + 4.0;
            let b = c.measure(&r.val, f_val, tw, false).0;
            let sx = tx + (tw - a - b) / 2.0;
            c.text(&r.text, f_row, Rect::new(sx, y, a + 2.0, h), Align::Left, false, ink);
            c.text(&r.val, f_val, Rect::new(sx + a, y, b + 4.0, h), Align::Left, false, if r.is_sum() { GOLD } else if r.on { TEXT } else { Color(TEXT.0, 0.82) });
        }

        // тир: P — префикс, S — суффикс (для второй строки гибрида не дублируем P/S, а рисуем тонкую связку)
        let left = Rect::new(x0 + 8.0, y, 34.0, h);
        if let Some((tier, _)) = r.tier {
            let (p, col) = match r.suffix {
                Some(false) => ("P", PREFIX),
                Some(true) => ("S", SUFFIX),
                None => ("T", DIM),
            };
            if cont {
                c.line((x0 + 25.0, y + 3.0), (x0 + 25.0, y + h - 5.0), 1.5, Color(col.0, if quiet { 0.3 } else { 0.45 }));
            } else {
                c.text(&format!("{p}{tier}"), F_BOLD, left, Align::Center, false, Color(col.0, if quiet { 0.55 } else if tier <= 3 { 1.0 } else { 0.6 }));
            }
        } else if r.sect == Sect::Rune {
            c.text(if ru { "руна" } else { "rune" }, F_TINY, left, Align::Center, false, FAINT);
        } else if r.kind == Kind::Enchant {
            c.text(if ru { "чары" } else { "ench" }, F_TINY, left, Align::Center, false, FAINT);
        }
        // оценка по рынку: 0–10
        let right = Rect::new(x0 + MAIN - 46.0, y, 38.0, h);
        if r.merged {
            c.text("∑", F_SMALL, right, Align::Center, false, FAINT);
        } else if r.score >= 0.0 {
            let v = r.score / 10.0;
            let col = if v >= 7.5 { GOLD } else if v >= 5.0 { Color(0xD3C7A8, 1.0) } else { FAINT };
            c.text(&format!("{v:.1}").replace('.', ","), F_SMALL, right, Align::Center, false, col);
        }

        // поля «мин» и «макс» напротив строки
        if r.value.is_some() {
            for (is_max, x, v) in [(false, x0 + MAIN + 6.0, r.min), (true, x0 + MAIN + 70.0, r.max)] {
                let b = Rect::new(x, y + (h - 19.0) / 2.0, 60.0, 19.0);
                let hot = self.hit(b, if is_max { Act::Max(i) } else { Act::Min(i) });
                let typing = self.edit.as_ref().filter(|e| e.row == i && e.max == is_max).cloned();
                // у вошедших в итог строк поля едва видны, пока на них не навели
                let k = if quiet && !hot && typing.is_none() { 0.4 } else { 1.0 };
                c.fill(b, 4.0, if typing.is_some() { Color(0x0C0D10, 1.0) } else if r.is_sum() { Color(BG.0, 1.0) } else { Color(CARD.0, k) });
                c.stroke(b, 4.0, 1.0, if typing.is_some() { GOLD } else if hot { FAINT } else if r.on && v.is_some() { Color(0xE0AE4F, 0.45) } else { Color(LINE.0, 0.7 * k) });
                if let Some(e) = &typing {
                    // курсор рисуем отдельно, чтобы число под ним не сдвигалось
                    let left = field_left(c, &e.text, b);
                    let mut at = |n: usize| (left + field_width(c, &e.text[..n])).round();
                    let (x, from, to) = (at(e.caret), at(e.picked().start), at(e.picked().end));
                    if to > from {
                        c.fill(Rect::new(from, b.y + 2.0, to - from, b.h - 4.0), 0.0, Color(GOLD.0, 0.45));
                    } else {
                        c.fill(Rect::new(x, b.y + 3.0, 1.0, b.h - 6.0), 0.0, GOLD);
                    }
                }
                let (s, col) = match (typing, v) {
                    (Some(e), _) => (if ru { e.text.replace('.', ",") } else { e.text }, TEXT),
                    (None, Some(v)) => (num(v).replace('.', if ru { "," } else { "." }), if r.on { TEXT } else if r.is_sum() { DIM } else { Color(FAINT.0, k) }),
                    (None, None) => (if is_max { if ru { "макс" } else { "max" } } else if ru { "мин" } else { "min" }.to_string(), Color(FAINT.0, 0.6 * k)),
                };
                c.text(&s, F_SMALL, b, Align::Center, false, col);
            }
        }
        y + h
    }

    fn presets(&mut self, c: &mut Canvas, plan: &Plan, x0: f32, y: f32, ru: bool) -> f32 {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        let wide = format!("{} (−{}%)", t("Расширенный", "Wider"), num(plan.slack * 100.0));
        let list = [(Preset::Quick, t("Быстрая цена", "Quick price")), (Preset::Exact, t("Точное совпадение", "Exact match")), (Preset::Wide, wide.as_str())];
        // меняют только диапазон чисел; какие строки выбраны, остаётся как было
        let w = (WIDE - 28.0) / 3.0;
        for (n, (p, s)) in list.into_iter().enumerate() {
            let r = Rect::new(x0 + 14.0 + n as f32 * w, y, w, 22.0);
            let hot = self.hit(r, Act::Preset(p));
            let on = plan.preset == p && !self.custom;
            let (cx, cy) = (r.x + 12.0, r.y + 11.0);
            c.dot(cx, cy, 6.0, if on { GOLD } else if hot { DIM } else { FAINT });
            c.dot(cx, cy, 4.8, Color(BG.0, 1.0));
            if on {
                c.dot(cx, cy, 2.8, GOLD);
            }
            c.text(s, F_ROW, Rect::new(r.x + 24.0, r.y, r.w - 24.0, r.h), Align::Left, false, if on || hot { TEXT } else { DIM });
        }
        y + 22.0 + 8.0
    }

    /// Точных лотов меньше трёх, а мягче без спроса не ищем.
    fn lonely(&self) -> bool {
        !self.dirty
            && self.plan.as_ref().is_some_and(|p| p.strict() && p.active() > 0)
            && matches!(&self.state, State::Done(f, _) if f.total < 3)
    }

    /// Искали только неопознанные, и лотов почти нет (0–2).
    fn unid_only(&self) -> bool {
        !self.dirty
            && matches!(&self.state, State::Done(f, _) if f.total < 3)
            && self.plan.as_ref().is_some_and(|p| p.rows.iter().any(|r| r.on && r.target == Target::Unidentified))
    }

    /// Поиск прошёл, условия те же, а лотов ни одного.
    pub fn empty(&self) -> bool {
        !self.dirty && matches!(&self.state, State::Done(f, _) if f.total == 0)
    }

    /// Самая неважная из отмеченных строк: её и стоит снять первой. Снимает только сам игрок.
    /// У уникальных вещей оценка значит удачность числа, а не важность, там не подсказываем.
    fn weak(&self) -> Option<usize> {
        if !self.empty() || self.spotless() || self.unid_only() || self.item.as_ref().is_none_or(|i| i.rarity == Rarity::Unique) {
            return None;
        }
        let rows = &self.plan.as_ref()?.rows;
        let on: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].on && rows[i].value.is_some() && rows[i].score >= 0.0).collect();
        on.iter().copied().filter(|_| on.len() > 1).min_by(|a, b| rows[*a].score.total_cmp(&rows[*b].score))
    }

    fn card_height(&self) -> f32 {
        match &self.state {
            State::Approx(a) => a.card_height(),
            State::Done(_, Some(e)) if done_liquidity_note(e, true).is_some() => 96.0,
            _ => 78.0,
        }
    }

    // ------------------------------------------------------------------ кнопка, цена и что делать дальше
    fn foot_height(&self) -> f32 {
        let go = if self.plan.as_ref().is_some_and(|p| p.searchable()) { 46.0 } else { 0.0 };
        go + self.card_height() + 8.0 + if self.spotless() || self.unid_only() || self.lonely() { 44.0 } else { 0.0 }
    }

    fn foot(&mut self, c: &mut Canvas, market: &Market, x0: f32, mut y: f32, width: f32, ru: bool) -> f32 {
        if self.plan.as_ref().is_some_and(|p| p.searchable()) {
            y = self.go(c, market, x0, y, width, ru);
        }
        let r = Rect::new(x0 + 10.0, y, width - 20.0, self.card_height());
        c.fill(r, 8.0, CARD);
        if self.empty() {
            c.fill(r, 8.0, Color(BAD.0, 0.1));
            c.stroke(r, 8.0, 1.0, Color(BAD.0, 0.7));
        }
        self.price(c, r, market, ru);
        if self.dirty && matches!(self.state, State::Done(..) | State::Approx(..)) {
            self.outdated(c, r, ru);
        }
        y += r.h + 8.0;
        // под ценой, отдельно от кнопки поиска и другого цвета: вместо «Обновить» её не нажать
        let spotless = self.spotless();
        let unid_only = !spotless && self.unid_only();
        if spotless || unid_only || self.lonely() {
            let ready = self.wait() == 0;
            let r = Rect::new(x0 + (width - 300.0) / 2.0, y, 300.0, 34.0);
            let act = if spotless { Act::Any } else if unid_only { Act::AnyUnid } else { Act::Similar };
            let hot = ready && self.hit(r, act);
            let ink = if ready { RUNE } else { FAINT };
            c.fill(r, 8.0, Color(ink.0, if hot { 0.4 } else if ready { 0.22 } else { 0.06 }));
            c.stroke(r, 8.0, 1.0, ink);
            let s = match (spotless, unid_only, ru) {
                (true, _, true) => "Искать любые",
                (true, _, _) => "Search any",
                (_, true, true) => "Искать с опознанными",
                (_, true, _) => "Include identified",
                (_, _, true) => "Показать похожие",
                _ => "Show similar",
            };
            c.text(s, font(15.0, true), r, Align::Center, false, if ready { TEXT } else { DIM });
            y += 44.0;
        }
        y
    }

    /// Искали только осквернённые, и не нашлось ни одной.
    fn spotless(&self) -> bool {
        !self.dirty
            && matches!(&self.state, State::Done(f, _) if f.total == 0)
            && self.item.as_ref().is_some_and(|i| i.corrupted)
            && self.plan.as_ref().is_some_and(|p| p.rows.iter().any(|r| r.on && r.target == Target::Corrupted))
    }

    // ------------------------------------------------------------------ кнопка поиска
    /// Сразу под строками предмета, большая и по центру. Она же показывает отсчёт лимита.
    fn go(&mut self, c: &mut Canvas, market: &Market, x0: f32, y: f32, width: f32, ru: bool) -> f32 {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        let left = self.wait();
        let busy = matches!(self.state, State::Busy);
        let s = match &self.state {
            _ if left > 0 => format!("{} {}", t("Лимит trade2, ещё", "trade2 limit,"), mmss(left)),
            State::Busy => t("Ищу…", "Searching…").into(),
            State::Fail(_) if !self.dirty => t("Повторить", "Retry").into(),
            State::Exchange(_) => t("Найти лоты", "Find listings").into(),
            State::Approx(_) if !self.dirty => t("Найти лоты", "Find listings").into(),
            State::Done(..) if self.empty() && self.again.is_some() => t("Точно искать ещё раз?", "Search again?").into(),
            State::Done(..) if !self.dirty && self.limit.is_none() => t("Обновить", "Refresh").into(),
            _ => t("Искать", "Search").to_string(),
        };
        let w = (width - 20.0).min(300.0);
        let r = Rect::new(x0 + (width - w) / 2.0, y, w, 38.0);
        let hot = left == 0 && !busy && self.hit(r, Act::Refresh);
        // золотая — поиск ждёт нажатия, серая — цена уже свежая (и при trust >= 2 для Approx / надёжной цене биржи)
        let exchange_weak = self.item.as_ref().is_some_and(|i| market.thin(&i.base_en)) || market.old(self.now);
        let need = left == 0
            && !busy
            && match &self.state {
                State::Exchange(_) => self.dirty || self.limit.is_some() || exchange_weak,
                State::Approx(e) => self.dirty || self.limit.is_some() || e.trust() <= 1,
                _ => self.dirty || self.limit.is_some() || self.again.is_some() || !matches!(self.state, State::Done(..)),
            };
        c.fill(r, 8.0, match (need, hot) {
            (true, hot) => Color(GOLD.0, if hot { 0.45 } else { 0.3 }),
            (_, true) => CARD_HOT,
            _ => CARD,
        });
        c.stroke(r, 8.0, 1.0, if need { GOLD } else { LINE });
        c.text(&s, font(16.0, true), r, Align::Center, false, if left > 0 || busy { DIM } else { TEXT });
        y + 38.0 + 8.0
    }

    /// Кнопка под наградами ритуала, книгой экспедиции или «Неизведанными водами». Нет вещей без цены — нет и кнопки.
    fn hunt_button(&mut self, c: &mut Canvas, x0: f32, y: f32, width: f32, ru: bool) -> f32 {
        let left = self.wait();
        let busy = matches!(self.hunt, Hunt::Site | Hunt::Trade(..));
        if self.unpriced == 0 && !busy {
            return y;
        }
        let s = match &self.hunt {
            Hunt::Site => if ru { "Смотрю цены на сайте…" } else { "Checking site prices…" }.into(),
            Hunt::Trade(n, all) => if ru {
                format!("Ищу цены: {} из {all}", (n + 1).min(*all))
            } else {
                format!("Checking prices: {} of {all}", (n + 1).min(*all))
            },
            _ if left > 0 => if ru {
                format!("Лимит trade2, ещё {}", mmss(left))
            } else {
                format!("trade2 rate limit, {} left", mmss(left))
            },
            _ => if ru {
                format!("Найти цены ({})", self.unpriced)
            } else {
                format!("Find prices ({})", self.unpriced)
            },
        };
        let w = (width - 20.0).min(300.0);
        let r = Rect::new(x0 + (width - w) / 2.0, y + 2.0, w, 38.0);
        let ready = left == 0 && !busy;
        let hot = ready && self.hit(r, Act::Prices);
        c.fill(r, 8.0, if ready { Color(GOLD.0, if hot { 0.45 } else { 0.3 }) } else { CARD });
        c.stroke(r, 8.0, 1.0, if ready { GOLD } else { LINE });
        c.text(&s, font(16.0, true), r, Align::Center, false, if ready { TEXT } else { DIM });
        let mut y = y + 2.0 + 38.0 + 8.0;
        if let Hunt::Fail(e) = &self.hunt {
            let h = c.measure(e, F_SMALL, width - 40.0, true).1;
            c.text(e, F_SMALL, Rect::new(x0 + 20.0, y, width - 40.0, h), Align::Center, true, DIM);
            y += h + 8.0;
        }
        y
    }

    // ------------------------------------------------------------------ цена
    /// Условия уже другие: прежнюю цену гасим и говорим, что она прежняя.
    fn outdated(&self, c: &mut Canvas, r: Rect, ru: bool) {
        c.fill(r, 8.0, Color(CARD.0, 0.62));
        c.fill(Rect { h: 22.0, ..r }, 8.0, CARD);
        let msg = match &self.state {
            State::Approx(_) if r.w < 430.0 => if ru { "Фильтры изменены — нажми «Искать»" } else { "Filters changed — press Search" },
            State::Approx(Approx::Map(_)) => if ru { "Фильтры изменены — примерная оценка карты. Нажми «Искать»" } else { "Filters changed — estimated map price. Press Search" },
            State::Approx(Approx::Unique(_)) => if ru { "Фильтры изменены — примерная оценка уника. Нажми «Искать»" } else { "Filters changed — estimated unique price. Press Search" },
            _ => if ru { "Это цена по прежним условиям. Нажми «Искать»" } else { "This price is for the previous filters. Press Search" },
        };
        c.text(msg, F_LABEL, Rect::new(r.x + 14.0, r.y + 3.0, r.w - 28.0, 16.0), Align::Center, false, GOLD);
    }

    fn price(&mut self, c: &mut Canvas, r: Rect, m: &Market, ru: bool) {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        let line = |c: &mut Canvas, dy: f32, h: f32, s: &str, f: Font, col: Color| c.text(s, f, Rect::new(r.x + 14.0, r.y + dy, r.w - 28.0, h), Align::Center, true, col);
        match self.state.clone() {
            State::Busy => {
                let left = self.pace_left();
                if left > 0 {
                    let title = if ru { format!("Жду окно лимита: {left} с") } else { format!("Waiting for rate limit: {left}s") };
                    line(c, 14.0, 26.0, &title, font(16.0, true), TEXT);
                    line(c, 42.0, 20.0, t("Слишком частые запросы — поиск пойдёт сам", "Too many requests — search will start automatically"), F_SMALL, DIM);
                } else {
                    line(c, 14.0, 26.0, t("Ищу похожие вещи…", "Looking for similar items…"), font(16.0, true), TEXT);
                    let s = if self.net_waited >= 4 { format!("{} {} {}", t("trade2 отвечает медленно:", "trade2 is slow:"), self.net_waited, t("с", "s")) } else { t("Обычно пара секунд", "Usually a couple of seconds").into() };
                    line(c, 42.0, 20.0, &s, F_SMALL, DIM);
                }
            }
            State::Limit => {
                let left = self.wait();
                line(c, 10.0, 26.0, if left > 0 { t("Лимит запросов trade2", "trade2 request limit") } else { t("Лимит прошёл", "Limit is over") }, font(16.0, true), TEXT);
                let s = if left > 0 {
                    format!("{} {}{}", t("Искать можно через", "Search again in"), mmss(left), t(", потом нажми «Искать»", ", then press Search"))
                } else {
                    t("Нажми «Искать»", "Press Search").into()
                };
                line(c, 38.0, 34.0, &s, F_SMALL, DIM);
            }
            // отказ относился к прежним условиям
            State::Fail(_) if self.dirty => line(c, 20.0, 38.0, t("Условия изменены, нажми «Искать»", "Filters changed, press Search"), F_BOLD, DIM),
            State::Ask => {
                let s = if ru { format!("Нажми «Искать» или ещё раз {}", self.hotkey) } else { format!("Press Search or {} again", self.hotkey) };
                line(c, 10.0, 26.0, &s, font(16.0, true), TEXT);
                line(c, 38.0, 34.0, t("Лимит trade2 почти на исходе — оставил последний запас на ручной поиск. Чуть позже автопоиск вернётся сам", "trade2 limit is nearly spent — keeping the last reserve for manual search. Auto-search will resume shortly"), F_SMALL, DIM);
            }
            State::Fail(e) => {
                line(c, 5.0, 20.0, t("Цена не получена", "No price"), F_BOLD, BAD);
                line(c, 25.0, 50.0, &e, F_SMALL, DIM);
            }
            State::Idle => line(c, 20.0, 38.0, t("Выбери строки, по которым искать", "Pick the lines to search by"), F_BOLD, DIM),
            State::Exchange(ex) => {
                let thin = self.item.as_ref().is_some_and(|i| m.thin(&i.base_en));
                if thin {
                    line(c, 5.0, 16.0, t("Цена на бирже: мало сделок, ненадёжна", "Exchange price: few trades, unreliable"), F_LABEL, BAD);
                } else {
                    line(c, 5.0, 16.0, t("Цена на бирже", "Exchange price"), F_LABEL, DIM);
                }
                let n = self.item.as_ref().map_or(1, |i| i.stack.max(1));
                self.big(c, r, ex * n as f32, m.divine, "");
                let aged = m.old(self.now);
                let when = format!("{} {}", if aged { t("старые данные от", "old data from") } else { t("данные за", "as of") }, clock(m.epoch, self.now));
                let ink = if aged { BAD } else { DIM };
                let (v, u) = pretty(ex, m.divine);
                let each = format!(" {} × {n}   ·   ", t("за штуку", "each"));
                let row = Rect::new(r.x, r.y + 56.0, r.w, 16.0);
                if n > 1 {
                    flow(c, row, &[Bit::Text(&v, F_SMALL, DIM), Bit::Coin(u, 18.0), Bit::Text(&each, F_SMALL, DIM), Bit::Text(&when, F_SMALL, ink)]);
                } else {
                    flow(c, row, &[Bit::Text(&when, F_SMALL, ink)]);
                }
            }
            State::Approx(Approx::Map(e)) => {
                let age = self.now.saturating_sub(e.when);
                let aged = e.when > 0 && age >= 12 * 3600;
                let head = if e.when > 0 {
                    format!(
                        "{}  ·  {} {}",
                        t("Примерная цена", "Estimated price"),
                        if aged { t("старые данные от", "old data from") } else { t("данные за", "as of") },
                        clock(e.when, self.now)
                    )
                } else {
                    t("Примерная цена", "Estimated price").to_string()
                };
                line(c, 5.0, 16.0, &head, F_LABEL, if aged { BAD } else { DIM });
                let prefix = if e.ceiling { "≤ " } else { "≈ " };
                self.big(c, r, e.ex, e.divine, prefix);
                let (word, col) = match e.trust {
                    3 => (t("высокая", "high"), GOOD),
                    2 => (t("средняя", "medium"), GOLD),
                    _ => (t("низкая", "low"), BAD),
                };
                let conf = format!("      {} ", t("Надёжность:", "Confidence:"));
                let row = Rect::new(r.x, r.y + 56.0, r.w, 16.0);
                if e.ceiling {
                    flow(c, row, &[Bit::Text(t("Ориентир по полу", "Floor reference"), F_SMALL, DIM), Bit::Text(&conf, F_SMALL, DIM), Bit::Text(word, F_LABEL, col)]);
                } else {
                    let ((lo, lu), (hi, hu)) = pretty_pair(e.low, e.high, e.divine);
                    let range_lbl = format!("{} ", t("Диапазон:", "Range:"));
                    let mut bits = vec![Bit::Text(&range_lbl, F_SMALL, DIM)];
                    if (&lo, lu) != (&hi, hu) {
                        bits.push(Bit::Text(&lo, F_SMALL, TEXT));
                        if lu != hu {
                            bits.push(Bit::Coin(lu, 18.0));
                        }
                        bits.push(Bit::Text(" – ", F_SMALL, DIM));
                    }
                    bits.extend([Bit::Text(&hi, F_SMALL, TEXT), Bit::Coin(hu, 18.0), Bit::Text(&conf, F_SMALL, DIM), Bit::Text(word, F_LABEL, col)]);
                    flow(c, row, &bits);
                }
            }
            State::Approx(Approx::Unique(e)) => {
                let wide = r.w >= 430.0;
                // Строка 1: заголовок + опциональный бейдж тренда справа
                let head = if e.aged && !wide {
                    format!("{} {}", t("Примерная · от", "Est. · as of"), clock(e.when, self.now))
                } else {
                    format!(
                        "{}  ·  {} {}",
                        t("Примерная цена", "Estimated price"),
                        if e.aged { t("старые данные от", "old data from") } else { t("данные за", "as of") },
                        clock(e.when, self.now)
                    )
                };
                if let Some(pct) = e.trend_pct {
                    let badge = if pct >= 0 { format!("▲ +{pct}%") } else { format!("▼ {pct}%") };
                    let bcol = if pct >= 0 { GOOD } else { BAD };
                    let bw = c.measure(&badge, F_LABEL, 90.0, false).0 + 8.0;
                    c.text(&head, F_LABEL, Rect::new(r.x + 14.0, r.y + 5.0, r.w - 28.0 - bw - 8.0, 16.0), Align::Left, false, if e.aged { BAD } else { DIM });
                    c.text(&badge, F_LABEL, Rect::new(r.x + r.w - 14.0 - bw, r.y + 5.0, bw, 16.0), Align::Right, false, bcol);
                } else {
                    line(c, 5.0, 16.0, &head, F_LABEL, if e.aged { BAD } else { DIM });
                }

                // Строка 2: главная цена или диапазон `low – high`
                if e.is_range {
                    let ((lo, lu), (hi, hu)) = pretty_pair(e.low, e.high, e.divine);
                    if (&lo, lu) == (&hi, hu) {
                        self.big(c, r, e.low, e.divine, "≈ ");
                    } else {
                        let mut f = if !wide && lu != hu { font(22.0, true) } else { font(25.0, true) };
                        let mut sz = if !wide && lu != hu { 26.0 } else { 30.0 };
                        let approx_w = c.measure(&format!("{lo} – {hi}"), f, 500.0, false).0 + sz * if lu != hu { 2.3 } else { 1.2 };
                        if approx_w > r.w - 24.0 {
                            f = font(20.0, true);
                            sz = 24.0;
                        }
                        let mut bits = vec![Bit::Text(&lo, f, TEXT)];
                        if lu != hu {
                            bits.push(Bit::Coin(lu, sz));
                        }
                        bits.extend([Bit::Text(" – ", f, DIM), Bit::Text(&hi, f, TEXT), Bit::Coin(hu, sz)]);
                        flow(c, Rect::new(r.x, r.y + 19.0, r.w, 36.0), &bits);
                    }
                } else {
                    self.big(c, r, e.ex, e.divine, e.prefix);
                }

                // Строка 3 (только при 96 px): шкала роллов (+ до 1 приоритетного чипа) или чипы причин
                let has_row3 = e.roll_pct.is_some() || !e.chips.is_empty();
                if has_row3 {
                    let ry = r.y + 56.0;
                    let max_row_w = r.w - 24.0;
                    if let Some(pct) = e.roll_pct {
                        let chip = e.chips.first().map(|s| s.as_str());
                        let chip_str = chip.map(|s| format!("  ·  {s}")).unwrap_or_default();
                        let chip_w = if chip.is_some() { c.measure(&chip_str, F_LABEL, max_row_w, false).0 } else { 0.0 };
                        let base_lbl = format!("{} {pct}%", t("Ключ. ролл", "Key roll"));
                        let full_lbl = if e.has_spike {
                            format!("{base_lbl} · {}", t("есть топ", "has top"))
                        } else if let Some(mx) = e.roll_max_pct.filter(|&m| m >= 70 && pct < 55) {
                            format!("{base_lbl} · {} {mx}%", t("макс", "max"))
                        } else {
                            base_lbl.clone()
                        };
                        let bar_w = 64.0;
                        let gap = 8.0;
                        let lw_full = c.measure(&full_lbl, F_SMALL, max_row_w, false).0;
                        let (label, lw) = if bar_w + gap + lw_full + chip_w <= max_row_w {
                            (full_lbl, lw_full)
                        } else {
                            let lw_base = c.measure(&base_lbl, F_SMALL, max_row_w, false).0;
                            (base_lbl, lw_base)
                        };
                        let total_w = (bar_w + gap + lw + chip_w).min(max_row_w);
                        let sx = r.x + (r.w - total_w) * 0.5;
                        let bar = Rect::new(sx, ry + 6.0, bar_w, 5.0);
                        c.fill(bar, 2.5, LINE);
                        let fill_w = (bar_w * (pct as f32 / 100.0).clamp(0.04, 1.0)).max(3.0);
                        let bcol = if e.has_spike {
                            GOLD
                        } else if pct >= 75 {
                            GOOD
                        } else if pct >= 40 {
                            GOLD
                        } else {
                            DIM
                        };
                        c.fill(Rect::new(sx, ry + 6.0, fill_w, 5.0), 2.5, bcol);
                        c.text(&label, F_SMALL, Rect::new(sx + bar_w + gap, ry, lw + 4.0, 18.0), Align::Left, false, DIM);
                        if chip.is_some() {
                            let cx = sx + bar_w + gap + lw;
                            let cw = (r.x + r.w - 12.0 - cx).max(0.0);
                            if cw > 10.0 {
                                c.text(&chip_str, F_LABEL, Rect::new(cx, ry, cw, 18.0), Align::Left, false, GOLD);
                            }
                        }
                    } else {
                        let mut joined = e.chips.join("  ·  ");
                        if !wide && c.measure(&joined, F_LABEL, 600.0, false).0 > max_row_w {
                            joined = joined.replace("Осквернено (Ctrl+Alt+C)", "Осквернено").replace("Corrupted (Ctrl+Alt+C)", "Corrupted");
                        }
                        let cf = if c.measure(&joined, F_LABEL, 600.0, false).0 > max_row_w { F_SMALL } else { F_LABEL };
                        c.text(&joined, cf, Rect::new(r.x + 12.0, ry, max_row_w, 18.0), Align::Center, false, GOLD);
                    }
                }

                // Строка 4: рыночный коридор + надёжность
                let ((mlo, mlu), (mhi, mhu)) = pretty_pair(e.market_low, e.market_high, e.divine);
                let (word, col) = match (e.trust, wide) {
                    (3, true) => (t("высокая", "high"), GOOD),
                    (3, false) => (t("выс.", "high"), GOOD),
                    (2, true) => (t("средняя", "medium"), GOLD),
                    (2, false) => (t("средн.", "med."), GOLD),
                    (_, true) => (t("низкая", "low"), BAD),
                    (_, false) => (t("низк.", "low"), BAD),
                };
                let mkt_lbl = format!("{} ", t("Рынок:", "Market:"));
                let conf_lbl = if wide {
                    format!("  ·  {} ", t("Надёжность:", "Confidence:"))
                } else {
                    format!(" · {} ", t("Надёжн.:", "Conf.:"))
                };
                let mut bits = vec![Bit::Text(&mkt_lbl, F_SMALL, DIM)];
                if (&mlo, mlu) != (&mhi, mhu) {
                    bits.push(Bit::Text(&mlo, F_SMALL, TEXT));
                    if mlu != mhu {
                        bits.push(Bit::Coin(mlu, 17.0));
                    }
                    bits.push(Bit::Text(" – ", F_SMALL, DIM));
                }
                bits.extend([Bit::Text(&mhi, F_SMALL, TEXT), Bit::Coin(mhu, 17.0), Bit::Text(&conf_lbl, F_SMALL, DIM), Bit::Text(word, F_LABEL, col)]);
                let y4 = if has_row3 { r.y + 76.0 } else { r.y + 56.0 };
                flow(c, Rect::new(r.x, y4, r.w, 16.0), &bits);
            }
            State::Done(f, None) => {
                let weak = self.weak().is_some();
                let ex_msg;
                let (a, b) = if f.total == 0 && self.again.is_some() {
                    (t("Лотов нет", "Nothing for sale"), t("Условия те же, ответ почти наверняка будет тот же. Нажми ещё раз, если нужен повтор", "Same filters, most likely the same answer. Press again to repeat"))
                } else if self.spotless() {
                    (t("Лотов нет", "Nothing for sale"), t("Осквернённых таких вещей не продают. «Искать любые» добавит неосквернённые", "No corrupted items like this. Search any adds uncorrupted ones"))
                } else if self.unid_only() && f.total == 0 {
                    (t("Лотов нет", "Nothing for sale"), t("Неопознанных таких вещей не продают. «Искать с опознанными» покажет все лоты", "No unidentified items like this. Include identified shows all listings"))
                } else if self.lonely() && f.total == 0 {
                    (t("Лотов нет", "Nothing for sale"), if weak {
                        t("Точно таких вещей не продают. Нажми «Показать похожие» или сними строку в рамке", "Nothing exactly like this. Press Show similar or untick the framed line")
                    } else {
                        t("Точно таких вещей не продают. Нажми «Показать похожие» или уменьши числа", "Nothing exactly like this. Press Show similar or lower the numbers")
                    })
                } else if f.total == 0 && self.item.as_ref().is_some_and(crate::eval::on_exchange) {
                    if let Some(ex) = self.item.as_ref().and_then(|i| m.get(&i.base_en)) {
                        let (v, u) = pretty(ex, m.divine);
                        ex_msg = if ru {
                            format!("На бирже Альвы — {v} {u}. Отдельных лотов на trade2 не нашлось.")
                        } else {
                            format!("Alva exchange price — {v} {u}. No individual listings on trade2.")
                        };
                        (t("Отдельных лотов нет", "No individual listings"), ex_msg.as_str())
                    } else {
                        (t("На бирже этой вещи нет", "Not on the exchange"), t("За последние сутки цены на неё нет, отдельных лотов тоже не нашлось.", "No price for the last day and no listings either."))
                    }
                } else if f.total == 0 {
                    (t("Лотов нет, даже похожих", "Nothing for sale, not even similar"), if weak { t("Сними строку в рамке или уменьши числа, потом нажми «Искать»", "Untick the framed line or lower the numbers, then press Search") } else { t("Уменьши числа и нажми «Искать». Возможно, вещь редкая и дорогая", "Lower the numbers and press Search") })
                } else if m.len() == 0 {
                    (t("Нет курса валют", "No currency rates"), t("Лоты ниже, но сложить их в одну цену не могу: курсы ещё не загрузились.", "Listings are below; the rates have not loaded yet."))
                } else {
                    (t("Лоты есть, но цену не сравнить", "Listings have no comparable price"), t("Посмотри список ниже", "See the list below"))
                };
                line(c, 8.0, 24.0, a, font(17.0, true), if f.total == 0 { BAD } else { TEXT });
                line(c, 34.0, 20.0, b, F_SMALL, TEXT);
                if let Some(a) = f.at.and_then(|t| old(t, ru)) {
                    line(c, 58.0, 16.0, &a, F_SMALL, FAINT);
                }
            }
            State::Done(f, Some(e)) => {
                let some;
                let head = if e.few {
                    // один продавец с десятью лотами цену не доказывает
                    let (n, lots) = (e.sellers, f.list.len().min(BASIS));
                    some = match (ru, lots > n) {
                        (true, true) => format!("Мало продавцов: {n}. Точной цены нет, просят"),
                        (true, _) => format!("Мало лотов: {n}. Точной цены нет, просят"),
                        (_, true) => format!("Few sellers: {n}. No exact price, asking"),
                        _ => format!("Few listings: {n}. No exact price, asking"),
                    };
                    some.as_str()
                } else if f.relaxed > 0 { t("Цена похожих вещей, не точно такой", "Price of similar items, not exact") } else { t("Оценочная стоимость", "Estimated value") };
                let aged = f.at.and_then(|t| old(t, ru)).map(|a| format!("{head}  ·  {a}"));
                line(c, 5.0, 16.0, aged.as_deref().unwrap_or(head), F_LABEL, DIM);
                let head_range = if let Some(cl) = e.clearing_low {
                    Some((cl, e.ex))
                } else if e.few && e.high > e.low * 1.02 {
                    Some((e.low, e.high))
                } else {
                    None
                };
                if let Some((rlo, rhi)) = head_range {
                    // две цены рядом честнее одной посередине (мало лотов или свежий лот ниже залежавшейся стены)
                    let ((lo, lu), (hi, hu)) = pretty_pair(rlo, rhi, m.divine);
                    if (&lo, lu) == (&hi, hu) {
                        self.big(c, r, rhi, m.divine, if e.few { "" } else { "≈ " });
                    } else {
                        let big = if r.w < 430.0 && lu != hu { font(22.0, true) } else { font(25.0, true) };
                        let sz = if r.w < 430.0 && lu != hu { 26.0 } else { 31.0 };
                        let mut bits = vec![Bit::Text(&lo, big, TEXT)];
                        if lu != hu {
                            bits.push(Bit::Coin(lu, sz));
                        }
                        bits.extend([Bit::Text(" – ", big, DIM), Bit::Text(&hi, big, TEXT), Bit::Coin(hu, sz)]);
                        flow(c, Rect::new(r.x, r.y + 19.0, r.w, 36.0), &bits);
                    }
                } else {
                    self.big(c, r, e.ex, m.divine, if e.few { "" } else { "≈ " });
                }
                // «Диапазон: 9,8–75 [значок]   Надёжность: средняя» — надёжность и словом, и цветом
                let ((lo, lu), (hi, hu)) = pretty_pair(e.low, e.high, m.divine);
                let (word, col) = match e.trust {
                    3 => (t("высокая", "high"), GOOD),
                    2 => (t("средняя", "medium"), GOLD),
                    _ => (t("низкая", "low"), BAD),
                };
                let head = format!("{} ", t("Диапазон:", "Range:"));
                let conf = format!("      {} ", t("Надёжность:", "Confidence:"));
                if e.few {
                    flow(c, Rect::new(r.x, r.y + 56.0, r.w, 16.0), &[Bit::Text(conf.trim_start(), F_SMALL, DIM), Bit::Text(word, F_LABEL, col)]);
                } else {
                    let mut bits = vec![Bit::Text(&head, F_SMALL, DIM)];
                    if (&lo, lu) != (&hi, hu) {
                        bits.push(Bit::Text(&lo, F_SMALL, TEXT));
                        if lu != hu {
                            bits.push(Bit::Coin(lu, 18.0));
                        }
                        bits.push(Bit::Text(" – ", F_SMALL, DIM));
                    }
                    bits.extend([Bit::Text(&hi, F_SMALL, TEXT), Bit::Coin(hu, 18.0), Bit::Text(&conf, F_SMALL, DIM), Bit::Text(word, F_LABEL, col)]);
                    flow(c, Rect::new(r.x, r.y + 56.0, r.w, 16.0), &bits);
                }
                if let Some((note, ncol)) = done_liquidity_note(&e, ru) {
                    c.text(&note, F_SMALL, Rect::new(r.x + 12.0, r.y + 75.0, r.w - 24.0, 16.0), Align::Center, false, ncol);
                }
            }
        }
    }

    fn big(&self, c: &mut Canvas, r: Rect, ex: f32, divine: f32, prefix: &str) {
        let (v, u) = pretty(ex, divine);
        let s = if prefix.is_empty() { v } else { format!("{prefix}{v}") };
        flow(c, Rect::new(r.x, r.y + 19.0, r.w, 36.0), &[Bit::Text(&s, font(25.0, true), TEXT), Bit::Coin(u, 31.0)]);
        if u == "div" && r.w >= 430.0 {
            let v = money(ex);
            let right = Rect::new(r.x + r.w - 130.0, r.y + 28.0, 118.0, 20.0);
            if coin::ready("ex") {
                c.text(&v, F_SMALL, Rect { w: 96.0, ..right }, Align::Right, false, FAINT);
                coin::draw(c, "ex", right.x + 108.0, right.y + 10.0, 20.0, 0.9);
            } else {
                c.text(&format!("{v} ex"), F_SMALL, right, Align::Right, false, FAINT);
            }
        }
    }

    // ------------------------------------------------------------------ лоты
    /// Сколько найдено, ссылка на сайт, обновление и три списка.
    fn market_bar(&mut self, c: &mut Canvas, x0: f32, mut y: f32, width: f32, ru: bool) -> f32 {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        if let State::Done(f, _) = &self.state {
            let total = if f.total >= 10000 { "10000+".to_string() } else { f.total.to_string() };
            c.text(&format!("{} / {total}", f.list.len()), F_SMALL, Rect::new(x0 + 16.0, y, 80.0, 22.0), Align::Left, false, if self.dirty { FAINT } else { DIM });
        }
        let open_slots = self.plan.as_ref().is_some_and(Plan::has_open_slots);
        let how = match &self.state {
            State::Approx(_) => t("Открыть поиск на сайте trade2", "Open search on trade2"),
            State::Done(f, _) if open_slots && f.relaxed == 1 => t("со свободным слотом мало, без него — на сайте", "few with open slot, without it — site"),
            State::Done(f, _) if f.relaxed == 1 || (open_slots && f.relaxed == 2) => t("точных мало, это похожие — на сайте", "few exact, similar shown — site"),
            State::Done(f, _) if f.relaxed == 2 && self.item.as_ref().is_some_and(|i| i.rarity == Rarity::Unique) => t("таких значений нет, цена только по имени — на сайте", "no such rolls, priced by name only — site"),
            State::Done(f, _) if f.relaxed >= 2 => t("только по двум главным строкам — на сайте", "two main lines only — site"),
            _ => t("Результаты на сайте trade2", "Results on the trade2 site"),
        };
        let w = c.measure(how, F_SMALL, 320.0, false).0;
        let web = Rect::new(x0 + (width - w) / 2.0 - 6.0, y, w + 12.0, 22.0);
        let hot = self.hit(web, Act::Web);
        c.text(how, F_SMALL, web, Align::Center, false, if hot { GOLD } else { DIM });
        c.line((web.x + 6.0, y + 19.0), (web.x + 6.0 + w, y + 19.0), 1.0, if hot { GOLD } else { LINE });
        y += 28.0;

        let money = match self.shop.currency {
            "divine" => t("Божественные", "Divine"),
            "exalted" => t("Возвышения", "Exalted"),
            "chaos" => t("Хаоса", "Chaos"),
            _ => t("Любая валюта", "Any currency"),
        };
        let on_ex = self.item.as_ref().is_some_and(crate::eval::on_exchange);
        let who = match self.shop.status {
            "online" => t("Продавец в сети", "Seller online"),
            "any" => t("Все (вкл. оффлайн)", "Any (incl. offline)"),
            _ if on_ex => t("Выкуп и в сети", "Buyout & online"),
            _ => t("Сразу купить", "Instant buyout"),
        };
        let when = LISTED.iter().find(|x| x.0 == self.shop.listed).map_or("", |x| if ru { x.1 } else { x.2 });
        let w = (width - 20.0 - 12.0) / 3.0;
        for (i, s) in [money, who, when].into_iter().enumerate() {
            let r = Rect::new(x0 + 10.0 + i as f32 * (w + 6.0), y, w, 27.0);
            let hot = self.hit(r, Act::Pick(i as u8));
            c.fill(r, 6.0, if hot { CARD_HOT } else { CARD });
            c.stroke(r, 6.0, 1.0, LINE);
            let mut dx = 10.0;
            if i == 0 && coin::ready(self.shop.currency) {
                coin::draw(c, self.shop.currency, r.x + 18.0, r.y + 13.5, 20.0, 1.0);
                dx = 31.0;
            }
            c.text(s, F_SMALL, Rect::new(r.x + dx, r.y, r.w - dx - 20.0, r.h), Align::Left, false, if i == 1 && self.shop.status == "online" { GOLD } else { TEXT });
            let (cx, cy) = (r.x + r.w - 14.0, r.y + 13.0);
            c.line((cx - 3.5, cy - 1.5), (cx, cy + 2.0), 1.4, DIM);
            c.line((cx, cy + 2.0), (cx + 3.5, cy - 1.5), 1.4, DIM);
        }
        y + 27.0 + 7.0
    }

    /// Таблица: просмотр, цена, ilvl, УВС или защита, аккаунт, когда выставлено.
    #[allow(clippy::too_many_arguments)]
    fn table(&mut self, c: &mut Canvas, pack: &Pack, f: &Found, x0: f32, mut y: f32, width: f32, ru: bool, fresh: bool) -> f32 {
        let t = |a: &'static str, b: &'static str| if ru { a } else { b };
        if f.list.is_empty() {
            return y;
        }
        let power = if f.list.iter().any(|l| l.dps > 0.0) { 1 } else if f.list.iter().any(|l| l.defence > 0.0) { 2 } else { 0 };
        let w = width - 20.0;
        let cx = x0 + 10.0;
        let k = w / 100.0;
        let cols = [(8.0 * k, 23.0 * k, Align::Right), (33.0 * k, 10.0 * k, Align::Center), (44.0 * k, 13.0 * k, Align::Center), (60.0 * k, 21.0 * k, Align::Left), (82.0 * k, 16.0 * k, Align::Right)];
        let fade = if fresh { 1.0 } else { 0.4 };
        let cell = |c: &mut Canvas, i: usize, y: f32, h: f32, s: &str, f: Font, col: Color| {
            let k = cols[i];
            c.text(s, f, Rect::new(cx + k.0, y, k.1, h), k.2, false, Color(col.0, col.1 * fade))
        };
        c.fill(Rect::new(cx, y, w, 27.0), 6.0, Color(0x2A2E38, 1.0));
        for (i, s) in [t("Цена", "Price"), "iLvl", ["", t("УВС", "DPS"), t("Защита", "Defence")][power], t("Аккаунт", "Account"), t("Выставлено", "Listed")].iter().enumerate() {
            cell(c, i, y, 27.0, s, F_LABEL, TEXT);
        }
        y += 28.0;
        for (n, l) in f.list.iter().enumerate() {
            let line = Rect::new(cx, y, w, 27.0);
            let open = self.open == Some(n);
            let hot = self.hit(line, Act::Lot(n));
            if open || hot {
                c.fill(line, 5.0, CARD);
            }
            // уголок: лот раскрывается, внутри его свойства
            let (ax, ay) = (cx + 13.0, y + 13.5);
            let a = Color(if hot || open { GOLD.0 } else { FAINT.0 }, fade);
            if open {
                c.line((ax - 4.0, ay - 2.0), (ax, ay + 2.0), 1.4, a);
                c.line((ax, ay + 2.0), (ax + 4.0, ay - 2.0), 1.4, a);
            } else {
                c.line((ax - 2.0, ay - 4.0), (ax + 2.0, ay), 1.4, a);
                c.line((ax + 2.0, ay), (ax - 2.0, ay + 4.0), 1.4, a);
            }
            let p = cols[0];
            let uw = if coin::ready(&l.currency) {
                coin::draw(c, &l.currency, cx + p.0 + p.1 - 9.5, y + 13.5, 22.0, fade);
                20.0
            } else {
                // иконки нет: пишем название
                let name = coin::short(&l.currency);
                let w = c.measure(name, F_SMALL, 70.0, false).0.min(70.0);
                c.text(name, F_SMALL, Rect::new(cx + p.0 + p.1 - w - 1.0, y, w + 3.0, 27.0), Align::Left, false, Color(GOLD.0, fade));
                w
            };
            let amt = money(l.amount);
            c.text(&amt, F_BOLD, Rect::new(cx + p.0, y, p.1 - uw - 5.0, 27.0), Align::Right, false, Color(TEXT.0, fade));
            if let Some(badge) = l.item.badge(ru) {
                let bw = c.measure(badge, F_TINY, 64.0, false).0.ceil() + 8.0;
                let pw = c.measure(&amt, F_BOLD, p.1, false).0;
                let price_left = cx + p.0 + p.1 - uw - 5.0 - pw;
                if cx + 22.0 + bw + 4.0 <= price_left {
                    let br = Rect::new(cx + 22.0, y + 6.0, bw, 15.0);
                    c.fill(br, 4.0, Color(CORRUPT.0, 0.16 * fade));
                    c.stroke(br, 4.0, 1.0, Color(CORRUPT.0, 0.48 * fade));
                    c.text(badge, F_TINY, br, Align::Center, false, Color(CORRUPT.0, fade));
                } else {
                    c.dot(cx + 25.0, y + 13.5, 3.0, Color(CORRUPT.0, fade));
                }
            }
            if l.ilvl > 0 {
                cell(c, 1, y, 27.0, &l.ilvl.to_string(), F_SMALL, DIM);
            }
            let v = [0.0, l.dps, l.defence][power];
            if v > 0.0 {
                cell(c, 2, y, 27.0, &format!("{v:.0}"), F_SMALL, TEXT);
            }
            cell(c, 3, y, 27.0, l.seller.split('#').next().unwrap_or(""), F_SMALL, DIM);
            cell(c, 4, y, 27.0, &age(self.now.saturating_sub(l.indexed) / 60, ru), F_SMALL, DIM);
            y += 27.0;
            if open {
                y = lot(c, pack, &l.item, cx, y, w, ru);
            }
            c.line((cx + 4.0, y), (cx + w - 4.0, y), 1.0, Color(LINE.0, 0.45));
        }
        if f.more() && fresh && self.limit.is_none() {
            let r = Rect::new(cx, y + 6.0, w, 26.0);
            let hot = self.more != More::Busy && self.hit(r, Act::More);
            c.fill(r, 6.0, if hot { CARD_HOT } else { CARD });
            let (s, ink) = match self.more {
                More::Ready => (t("Показать ещё 10", "Show 10 more"), TEXT),
                More::Busy => (t("Загружаю…", "Loading…"), DIM),
                More::Failed => (t("Не загрузилось, нажми ещё раз", "Not loaded, press again"), BAD),
            };
            c.text(s, F_SMALL, r, Align::Center, false, ink);
            y += 34.0;
        }
        y + 4.0
    }
}

/// Список с экрана: сколько, что, цена всей строки. Самое дорогое сверху и выделено.
fn scan_rows(c: &mut Canvas, list: &[crate::scan::Priced], m: &Market, x0: f32, mut y: f32, width: f32) -> f32 {
    let (left, right) = (x0 + 14.0, x0 + width - 14.0);
    let best = crate::scan::best(list);
    for (i, p) in list.iter().enumerate() {
        let top = best == Some(i);
        let f = &p.found;
        let lo = p.total();
        let hi = p.total_high();
        let has_range = matches!((lo, hi), (Some(a), Some(b)) if b > a * 1.05);
        let up_to = lo.is_none() && hi.is_some();
        let has_price = lo.is_some() || hi.is_some();
        // под названием — только то, что меняет доверие к цене или поясняет диапазон
        let mut notes: Vec<String> = vec![];
        if let Some(n) = &p.note {
            notes.push(n.clone());
        }
        if let (Some(e), true) = (p.each, f.count > 1 && !has_range) {
            let (v, u) = pretty(e, m.divine);
            notes.push(format!("{v} {u} за штуку"));
        }
        if p.thin {
            notes.push("мало сделок, цена ненадёжна".into());
        }
        if f.unsure {
            notes.push("количество не разобрал, цена за одну".into());
        }
        let h = if notes.is_empty() { 26.0 } else { 40.0 };
        let r = Rect::new(x0 + 10.0, y, width - 20.0, h);
        c.fill(r, 6.0, if top { Color(0xE0AE4F, 0.2) } else { CARD });
        let name = if f.count > 1 { format!("{}× {}", f.count, f.name) } else { f.name.clone() };
        // «Уровень умения 20: Кольцо морозного пламени» обычным шрифтом не помещается
        let price_pad = if has_range { 148.0 } else if up_to { 116.0 } else { 100.0 };
        let (room, usual) = ((r.w - price_pad).max(120.0), if top { F_BOLD } else { F_ROW });
        let f_name = if c.measure(&name, usual, 900.0, false).0 > room { F_SMALL } else { usual };
        let name_col = if p.special { RUNE } else if has_price { TEXT } else { DIM };
        c.text(&name, f_name, Rect::new(left + 4.0, y, room, 26.0), Align::Left, false, name_col);
        if !notes.is_empty() {
            let col = if p.thin || f.unsure { BAD } else if p.special { RUNE } else { DIM };
            c.text(&notes.join("  ·  "), F_SMALL, Rect::new(left + 4.0, y + 21.0, r.w - 20.0, 16.0), Align::Left, false, col);
        }
        let tint = if top { GOLD } else { TEXT };
        match (lo, hi) {
            (Some(a), Some(b)) if b > a * 1.05 => {
                let ((va, ua), (vb, ub)) = pretty_pair(a, b, m.divine);
                if (&va, ua) == (&vb, ub) {
                    coins_val(c, &vb, ub, right, y, tint);
                } else {
                    let x = coins_val(c, &vb, ub, right, y, tint);
                    c.text("–", F_ROW, Rect::new(x - 13.0, y, 12.0, 26.0), Align::Center, false, DIM);
                    if ua == ub {
                        c.text(&va, F_BOLD, Rect::new(x - 78.0, y, 64.0, 26.0), Align::Right, false, tint);
                    } else {
                        coins_val(c, &va, ua, x - 14.0, y, tint);
                    }
                }
            }
            (Some(t), _) => {
                coins(c, t, m.divine, right, y, tint);
            }
            (None, Some(b)) => {
                let x = coins(c, b, m.divine, right, y, DIM);
                c.text("до", F_SMALL, Rect::new(x - 24.0, y, 22.0, 26.0), Align::Right, false, DIM);
            }
            (None, None) if p.special => {
                c.text("особая", F_SMALL, Rect::new(right - 84.0, y, 80.0, 26.0), Align::Right, false, RUNE);
            }
            (None, None) => {
                c.text(if p.unsold { "не продают" } else if m.len() == 0 { "жду цены" } else { "нет цены" }, F_SMALL, Rect::new(right - 84.0, y, 80.0, 26.0), Align::Right, false, FAINT);
            }
        }
        y += h + 4.0;
    }
    let now = super::net::now();
    let when = match (m.len(), m.old(now)) {
        (0, _) => "Цены биржи ещё не загружены".to_string(),
        (_, true) => format!("Цены биржи старые, от {}: сайт не отвечает", clock(m.epoch, now)),
        _ => format!("Цены биржи за {}. Прокрутил книгу — нажми клавишу ещё раз", clock(m.epoch, now)),
    };
    c.text(&when, F_SMALL, Rect::new(left, y, right - left, 18.0), Align::Center, false, if m.old(now) { BAD } else { FAINT });
    if list.iter().any(|p| p.lots) {
        y += 16.0;
        c.text("Умения и уникальные вещи: цена по самым дешёвым лотам trade2", F_SMALL, Rect::new(left, y, right - left, 18.0), Align::Center, false, FAINT);
    }
    y + 22.0
}

fn tier_color(t: crate::waters::Tier) -> Color {
    match t {
        crate::waters::Tier::S => GOLD,
        crate::waters::Tier::A => RUNE,
        crate::waters::Tier::BPlus => GOOD,
        crate::waters::Tier::B => MOD,
        crate::waters::Tier::C => DIM,
    }
}

fn tag_color(t: crate::waters::Tag) -> Color {
    match t {
        crate::waters::Tag::XpOnly => BAD,
        crate::waters::Tag::GoldOnly => GOLD,
        crate::waters::Tag::FreeReveal => GOOD,
        crate::waters::Tag::NoXpLoss => RUNE,
        crate::waters::Tag::None => DIM,
    }
}

/// Карточка «Неизведанные воды» («Слухи об острове»): вердикт кластера, цена журнала и список островов.
fn waters_rows(c: &mut Canvas, w: &crate::waters::PricedReport, m: &Market, x0: f32, mut y: f32, width: f32) -> f32 {
    let ru = w.report.russian;
    let card_x = x0 + 10.0;
    let card_w = width - 20.0;
    let inner_x = card_x + 10.0;
    let inner_w = card_w - 20.0;

    // 1. Верхняя сводная плашка кластера + цена Expedition Logbook
    let accent = tier_color(w.report.verdict.accent_tier());
    let verdict_s = w.report.verdict.text(ru);
    let vh = c.measure(verdict_s, F_BOLD, inner_w, true).1.max(18.0);
    let logbook_label = if ru { "Журнал экспедиции" } else { "Expedition Logbook" };
    let sum_h = 8.0 + vh + 6.0 + 20.0 + 6.0;
    let sum_r = Rect::new(card_x, y, card_w, sum_h);
    c.fill(sum_r, 7.0, Color(accent.0, 0.14));
    c.stroke(sum_r, 7.0, 1.0, Color(accent.0, 0.48));
    c.text(verdict_s, F_BOLD, Rect::new(inner_x, y + 8.0, inner_w, vh), Align::Left, true, accent);

    let ly = y + 8.0 + vh + 6.0;
    c.text(logbook_label, F_SMALL, Rect::new(inner_x, ly, inner_w - 110.0, 20.0), Align::Left, false, DIM);
    match w.logbook_ex {
        Some(ex) => {
            let (val, unit) = pretty(ex, m.divine);
            let mut price_txt = format!("~{val} {}", coin::short(unit));
            if w.logbook_old {
                price_txt.push_str(if ru { " (устар.)" } else { " (stale)" });
            }
            c.text(&price_txt, F_LABEL, Rect::new(inner_x, ly, inner_w, 20.0), Align::Right, false, if w.logbook_old { BAD } else { GOLD });
        }
        None => {
            let dash = if m.len() == 0 { if ru { "жду цены" } else { "loading…" } } else { "—" };
            c.text(dash, F_SMALL, Rect::new(inner_x, ly, inner_w, 20.0), Align::Right, false, FAINT);
        }
    }
    y += sum_h + 6.0;

    // 2. Если шапка подтверждена, но слухи не прочитались (например, чат поверх текста)
    if w.islands.is_empty() {
        let msg = if ru {
            "Карточка распознана, но слухи не прочитались — убедитесь, что чат не перекрывает пергамент."
        } else {
            "Card detected, but rumours could not be read — make sure chat isn't covering the parchment."
        };
        let mh = c.measure(msg, F_SMALL, inner_w, true).1.max(20.0);
        let r = Rect::new(card_x, y, card_w, mh + 16.0);
        c.fill(r, 6.0, CARD);
        c.text(msg, F_SMALL, Rect::new(inner_x, y + 8.0, inner_w, mh), Align::Center, true, DIM);
        y += r.h + 8.0;
    }

    // 3. Карточки распознанных островов (отсортированы по убыванию ценности)
    for item in &w.islands {
        let isl = item.matched.island();
        let tc = tier_color(isl.tier);
        let tier_txt = isl.tier.label();
        let kind_txt = isl.kind.label(ru);
        let kind_w = c.measure(kind_txt, F_TINY, 100.0, false).0.ceil() + 4.0;
        let title = if item.matched.count > 1 {
            format!("×{} {}", item.matched.count, isl.name(ru))
        } else {
            isl.name(ru).to_string()
        };
        let badge_w = 24.0;
        let title_w = (inner_w - badge_w - 8.0 - kind_w - 6.0).max(80.0);
        let title_h = c.measure(&title, F_BOLD, title_w, true).1.max(18.0);

        let rumour_s = if ru { format!("«{}»", isl.rumour_ru) } else { format!("\"{}\"", isl.rumour_en) };
        let tag_badge = isl.tag.badge(ru);
        let sum_txt = isl.summary(ru);
        let sum_text_h = c.measure(sum_txt, F_SMALL, inner_w, true).1.max(16.0);

        let drops_txt = if item.drops.is_empty() {
            None
        } else {
            let parts: Vec<String> = item
                .drops
                .iter()
                .map(|d| {
                    let (v, u) = pretty(d.ex, m.divine);
                    format!("{} ~{} {}", d.name, v, coin::short(u))
                })
                .collect();
            Some(parts.join("  ·  "))
        };
        let drops_h = drops_txt.as_ref().map_or(0.0, |s| c.measure(s, F_SMALL, inner_w, true).1.max(16.0) + 5.0);

        let ch = 8.0 + title_h + 4.0 + 16.0 + 4.0 + sum_text_h + drops_h + 8.0;
        let r = Rect::new(card_x, y, card_w, ch);
        c.fill(r, 6.0, CARD);
        c.stroke(r, 6.0, 1.0, Color(if isl.tier == crate::waters::Tier::S { GOLD.0 } else { LINE.0 }, if isl.tier == crate::waters::Tier::S { 0.45 } else { 0.7 }));

        // Строка 1: бейдж тира + название + тип
        let mut cy = y + 8.0;
        let br = Rect::new(inner_x, cy + 1.0, badge_w, 16.0);
        c.fill(br, 4.0, Color(tc.0, 0.20));
        c.stroke(br, 4.0, 1.0, Color(tc.0, 0.55));
        c.text(tier_txt, F_TINY, br, Align::Center, false, tc);
        c.text(&title, F_BOLD, Rect::new(inner_x + badge_w + 8.0, cy, title_w, title_h), Align::Left, true, TEXT);
        c.text(kind_txt, F_TINY, Rect::new(inner_x + inner_w - kind_w, cy + 2.0, kind_w, 16.0), Align::Right, false, DIM);
        cy += title_h + 4.0;

        // Строка 2: слух (без курсива: F_SMALL + DIM в кавычках) + спецбейдж справа при наличии
        let mut rum_w = inner_w;
        if let Some(tag_s) = tag_badge {
            let tw = c.measure(tag_s, F_TINY, 160.0, false).0.ceil() + 10.0;
            let tr = Rect::new(inner_x + inner_w - tw, cy, tw, 15.0);
            let tcol = tag_color(isl.tag);
            c.fill(tr, 4.0, Color(tcol.0, 0.16));
            c.stroke(tr, 4.0, 1.0, Color(tcol.0, 0.48));
            c.text(tag_s, F_TINY, tr, Align::Center, false, tcol);
            rum_w = (inner_w - tw - 6.0).max(60.0);
        }
        c.text(&rumour_s, F_SMALL, Rect::new(inner_x, cy, rum_w, 16.0), Align::Left, false, DIM);
        cy += 16.0 + 4.0;

        // Строка 3: описание механики / босса
        c.text(sum_txt, F_SMALL, Rect::new(inner_x, cy, inner_w, sum_text_h), Align::Left, true, TEXT);
        cy += sum_text_h;

        // Строка 4: живые цены топ-дропа
        if let Some(ds) = &drops_txt {
            cy += 5.0;
            c.text(ds, F_SMALL, Rect::new(inner_x, cy, inner_w, drops_h - 5.0), Align::Left, true, GOLD);
        }
        y += ch + 5.0;
    }

    // 4. Подсказка о неполном распознавании и актуальности курсов
    if w.report.matched_lines < w.report.rumour_lines {
        let warn = if ru {
            format!("Распознано {} из {} строк слухов", w.report.matched_lines, w.report.rumour_lines)
        } else {
            format!("Recognized {} of {} rumour lines", w.report.matched_lines, w.report.rumour_lines)
        };
        c.text(&warn, F_SMALL, Rect::new(inner_x, y, inner_w, 18.0), Align::Center, false, BAD);
        y += 18.0;
    }
    let now = super::net::now();
    let when = match (m.len(), m.old(now)) {
        (0, _) => if ru { "Цены биржи ещё не загружены" } else { "Exchange prices not loaded yet" }.to_string(),
        (_, true) => if ru {
            format!("Цены биржи устарели ({})", clock(m.epoch, now))
        } else {
            format!("Exchange prices are stale ({})", clock(m.epoch, now))
        },
        _ => if ru {
            format!("Цены биржи за {}", clock(m.epoch, now))
        } else {
            format!("Exchange prices as of {}", clock(m.epoch, now))
        },
    };
    c.text(&when, F_SMALL, Rect::new(inner_x, y, inner_w, 18.0), Align::Center, false, if m.old(now) { BAD } else { FAINT });
    if w.islands.iter().any(|i| i.drops.iter().any(|d| d.lots)) {
        y += 16.0;
        let lots_note = if ru {
            "Уникальные вещи: цена по самым дешёвым лотам trade2"
        } else {
            "Uniques: price from cheapest trade2 listings"
        };
        c.text(lots_note, F_SMALL, Rect::new(inner_x, y, inner_w, 18.0), Align::Center, false, FAINT);
    }
    y + 22.0
}

/// Короткая подпись ликвидности в 4-й строке живой карточки `State::Done`.
fn done_liquidity_note(e: &Estimate, ru: bool) -> Option<(String, Color)> {
    if e.exact_1div_wall {
        return Some((if ru { "стена 1 div · лоты не выкупают" } else { "1 div stub wall · stale listings" }.into(), BAD));
    }
    if e.clearing_low.is_some() {
        return Some((if ru { "свежий лот ниже залежавшейся стены" } else { "fresh listing below stale wall" }.into(), GOLD));
    }
    if e.liquidity == Some(Liquidity::Stale) {
        let days = (e.age_h.unwrap_or(72) + 12) / 24;
        let msg = if ru { format!("лоты висят ~{days} дн.") } else { format!("listings sitting ~{days}d") };
        return Some((msg, GOLD));
    }
    if e.liquidity == Some(Liquidity::Fast) {
        return Some((if ru { "ликвидный рынок · свежие лоты" } else { "liquid market · fresh listings" }.into(), GOOD));
    }
    None
}

/// Цена от правого края влево по готовой паре `(текст, валюта)`. Возвращает левый край.
fn coins_val(c: &mut Canvas, v: &str, u: &str, right: f32, y: f32, tint: Color) -> f32 {
    if coin::ready(u) {
        coin::draw(c, u, right - 10.0, y + 13.0, 20.0, 1.0);
    } else {
        c.text(coin::short(u), F_SMALL, Rect::new(right - 28.0, y, 28.0, 26.0), Align::Right, false, GOLD);
    }
    let w = c.measure(v, F_BOLD, 90.0, false).0.ceil();
    let gap = if coin::ready(u) { 23.0 } else { 31.0 };
    c.text(v, F_BOLD, Rect::new(right - gap - w - 2.0, y, w + 2.0, 26.0), Align::Right, false, tint);
    right - gap - w - 2.0
}

/// Цена от правого края влево: сумма и значок валюты. Возвращает левый край.
fn coins(c: &mut Canvas, ex: f32, divine: f32, right: f32, y: f32, tint: Color) -> f32 {
    let (v, u) = pretty(ex, divine);
    coins_val(c, &v, u, right, y, tint)
}

/// Награды ритуала: место в сетке, название и цена от обычного экземпляра до удачного.
fn ritual_rows(c: &mut Canvas, list: &[crate::uniq::Reward], strange: &[String], m: &Market, x0: f32, mut y: f32, width: f32) -> f32 {
    let (left, right) = (x0 + 14.0, x0 + width - 18.0);
    let left_in = left + 34.0;
    for (i, r) in list.iter().enumerate() {
        let known = r.guesses.iter().any(|g| g.price.is_some());
        let wide = |p: (f32, f32)| p.1 > p.0 * 1.05;
        let max_days = r.guesses.iter().map(|g| g.days).max().unwrap_or(0);
        let any_thin = r.guesses.iter().any(|g| g.thin);
        let any_noisy = r.guesses.iter().any(|g| g.noisy);
        let mut notes: Vec<String> = vec![];
        if r.guesses.len() > 1 {
            notes.push("одно из этих: наведи курсор и посмотри".into());
        } else if r.guesses[0].price.is_some_and(|p| p.1 >= p.0 * 5.0 && p.1 >= 10.0) {
            notes.push("цена зависит от чисел, наведи курсор и проверь".into());
        } else if r.guesses[0].varied {
            notes.push("свойства случайные, наведи курсор и проверь".into());
        }
        if r.each && known {
            notes.push("цена за 1 шт.".into());
        }
        if any_thin {
            notes.push("мало сделок".into());
        }
        if any_noisy {
            notes.push("верх шумит".into());
        }
        if max_days > 0 {
            notes.push(format!("цене {max_days} дн."));
        }
        let top = i == 0 && known && r.guesses.len() == 1;
        let (font, tint) = if top { (F_BOLD, GOLD) } else { (F_ROW, TEXT) };
        // у каждой вещи своя строка и своя цена, длинное название переносится
        let lines: Vec<(f32, f32)> = r
            .guesses
            .iter()
            .map(|g| {
                let extra = if g.draft && g.price.is_some_and(wide) { 20.0 } else { 0.0 };
                let room = right - left_in - if g.price.is_some_and(wide) { 150.0 + extra } else { 84.0 };
                (room, c.measure(&g.name, font, room, true).1.max(18.0) + 8.0)
            })
            .collect();
        let notes_joined = notes.join("  ·  ");
        let notes_h = if notes.is_empty() { 0.0 } else { c.measure(&notes_joined, F_SMALL, right - left_in, true).1.max(15.0) };
        let h = lines.iter().map(|l| l.1).sum::<f32>() + notes_h;
        c.fill(Rect::new(x0 + 10.0, y, width - 20.0, h), 6.0, if top { Color(0xE0AE4F, 0.2) } else { CARD });
        c.text(&r.place, F_SMALL, Rect::new(left + 4.0, y, 28.0, 26.0), Align::Left, false, FAINT);
        let mut line = y;
        for (g, (room, nh)) in r.guesses.iter().zip(lines) {
            c.text(&g.name, font, Rect::new(left_in, line + 4.0, room, nh - 8.0), Align::Left, true, if g.price.is_some() { TEXT } else { DIM });
            match g.price {
                Some((low, high)) if wide((low, high)) => {
                    let ((va, ua), (vb, ub)) = pretty_pair(low, high, m.divine);
                    let lx = if (&va, ua) == (&vb, ub) {
                        coins_val(c, &vb, ub, right, line, tint)
                    } else {
                        let x = coins_val(c, &vb, ub, right, line, tint);
                        c.text("–", F_ROW, Rect::new(x - 14.0, line, 12.0, 26.0), Align::Center, false, DIM);
                        if ua == ub {
                            let w = c.measure(&va, F_BOLD, 68.0, false).0.ceil();
                            c.text(&va, F_BOLD, Rect::new(x - 84.0, line, 68.0, 26.0), Align::Right, false, tint);
                            x - 16.0 - w
                        } else {
                            coins_val(c, &va, ua, x - 16.0, line, tint)
                        }
                    };
                    if g.draft {
                        c.text("от", F_SMALL, Rect::new(lx - 24.0, line, 20.0, 26.0), Align::Right, false, DIM);
                    }
                }
                Some((p, _)) => {
                    let x = coins(c, p, m.divine, right, line, tint);
                    if g.draft {
                        c.text("от", F_SMALL, Rect::new(x - 24.0, line, 20.0, 26.0), Align::Right, false, DIM);
                    }
                }
                None => c.text(if g.unsold { "не продают" } else { "нет цены" }, F_SMALL, Rect::new(right - 80.0, line, 80.0, 26.0), Align::Right, false, FAINT),
            }
            line += nh;
        }
        if !notes.is_empty() {
            c.text(&notes_joined, F_SMALL, Rect::new(left_in, line - 4.0, right - left_in, notes_h), Align::Left, true, if any_noisy { GOLD } else { DIM });
        }
        y += h + 4.0;
    }
    let mut foot = vec![];
    if !strange.is_empty() {
        foot.push(format!("Не узнал: {}. Наведи курсор на вещь и нажми клавишу", strange.join(", ")));
    }
    let now = super::net::now();
    if m.len() > 0 && m.old(now) {
        foot.push(format!("Цены биржи старые, от {}: сайт не отвечает", clock(m.epoch, now)));
    }
    foot.push("Цена от обычного экземпляра до удачного".into());
    if list.iter().any(|r| r.guesses.iter().any(|g| g.draft)) {
        foot.push("«От»: цены удачных экземпляров ещё собираются".into());
    }
    for s in foot {
        let h = c.measure(&s, F_SMALL, right - left, true).1;
        c.text(&s, F_SMALL, Rect::new(left, y, right - left, h), Align::Center, true, FAINT);
        y += h + 4.0;
    }
    y + 4.0
}

/// Кусок строки: текст или значок валюты.
enum Bit<'a> {
    Text(&'a str, Font, Color),
    Coin(&'a str, f32),
}

/// Строка из текста и значков, вся целиком по центру.
fn flow(c: &mut Canvas, r: Rect, bits: &[Bit]) {
    // нет иконки — вместо неё название, кегль по месту
    let named = |size: f32| if size > 24.0 { font(15.0, true) } else { F_SMALL };
    // пробелы по краям DirectWrite в ширину не считает, поэтому меряем с точкой на конце
    let dot = |c: &mut Canvas, f: Font| c.measure(".", f, 50.0, false).0;
    let ws: Vec<f32> = bits
        .iter()
        .map(|b| match b {
            Bit::Text(s, f, _) => c.measure(&format!("{s}."), *f, 500.0, false).0 - dot(c, *f),
            Bit::Coin(code, size) if coin::ready(code) => size * 1.12,
            Bit::Coin(code, size) => c.measure(coin::short(code), named(*size), 60.0, false).0 + size * 0.4,
        })
        .collect();
    let mut x = r.x + (r.w - ws.iter().sum::<f32>()) / 2.0;
    for (b, w) in bits.iter().zip(&ws) {
        match b {
            Bit::Text(s, f, col) => c.text(s, *f, Rect::new(x, r.y, w + 8.0, r.h), Align::Left, false, *col),
            Bit::Coin(code, size) if coin::ready(code) => coin::draw(c, code, x + size * 0.62, r.y + r.h / 2.0 + size * 0.03, *size, 1.0),
            Bit::Coin(code, size) => c.text(coin::short(code), named(*size), Rect::new(x + size * 0.2, r.y, w + 4.0, r.h), Align::Left, false, GOLD),
        }
        x += w;
    }
}

/// Раскрытый лот — та же карточка, что в игре: картинка, база, требования, защита или урон,
/// все свойства с тирами, а под ними суммы и пометки.
fn lot(c: &mut Canvas, pack: &Pack, l: &Lot, x: f32, y: f32, w: f32, ru: bool) -> f32 {
    /// Строка карточки: подпись слева, текст, выделенное число, цвета и высота.
    struct Line {
        tag: String,
        text: String,
        val: String,
        ink: Color,
        val_ink: Color,
        h: f32,
        grouped: bool,
        bold: bool,
    }
    const SIDE: f32 = 86.0;
    let t = |a: &'static str, b: &'static str| if ru { a } else { b };
    let tint = match l.rarity.as_str() {
        "Magic" => Color(0x9AA0FF, 1.0),
        "Rare" => Color(0xF0DC6E, 1.0),
        "Unique" => Color(0xD9803F, 1.0),
        _ => TEXT,
    };
    // куски карточки, между ними черта
    let mut parts: Vec<Vec<Line>> = vec![];
    let plain = |text: String, val: String, val_ink: Color| Line { tag: String::new(), text, val, ink: DIM, val_ink, h: 18.0, grouped: false, bold: false };

    let mut head = vec![];
    let class = l.class(pack, ru);
    if !class.is_empty() {
        head.push(plain(class.into(), String::new(), TEXT));
    }
    if l.ilvl > 0 {
        head.push(plain(t("Уровень предмета:", "Item level:").into(), l.ilvl.to_string(), TEXT));
    }
    if !l.needs.is_empty() {
        head.push(plain(t("Требуется:", "Requires:").into(), l.requires(ru), TEXT));
    }
    if l.sockets > 0 {
        head.push(plain(t("Гнёзда:", "Sockets:").into(), l.sockets.to_string(), TEXT));
    }
    parts.push(head);

    let mut props: Vec<Line> = l
        .props
        .iter()
        .map(|p| {
            let name = if ru { crate::lot::label(&p.name) } else { &p.name };
            plain(if p.value.is_empty() { name.into() } else { format!("{name}:") }, l.value(p), if p.up { MOD } else { TEXT })
        })
        .collect();
    if let Some((name, v)) = l.power(ru) {
        props.push(plain(format!("{name}:"), v, GOLD));
    }
    parts.push(props);

    let mods = |c: &mut Canvas, part: Part| -> Vec<Line> {
        l.mods
            .iter()
            .filter(|m| m.part == part)
            .map(|m| {
                let text = Lot::say(pack, &m.text, ru);
                let h = c.measure(&text, F_SMALL, w - 2.0 * 52.0, true).1 + 4.0;
                let (tag, ink) = match part {
                    Part::Enchant => (t("чары", "ench").to_string(), RUNE),
                    Part::Rune => (t("руна", "rune").to_string(), RUNE),
                    _ => (m.tier.clone(), MOD),
                };
                Line { tag, text, val: String::new(), ink, val_ink: TEXT, h, grouped: part == Part::Affix && m.text.contains('\n'), bold: false }
            })
            .collect()
    };
    parts.push(mods(c, Part::Enchant));
    parts.push(mods(c, Part::Rune));
    parts.push(l.skills.iter().map(|s| Line { ink: MOD, ..plain(format!("{} {}", t("Дарует умение:", "Grants Skill:"), Lot::skill(pack, s, ru)), String::new(), TEXT) }).collect());
    parts.push(mods(c, Part::Implicit));
    parts.push(mods(c, Part::Affix));
    parts.push(l.totals(ru).into_iter().map(|s| Line { ink: TEXT, ..plain(s, String::new(), TEXT) }).collect());
    parts.push(l.marks(ru).into_iter().map(|s| Line { ink: CORRUPT, bold: true, ..plain(s.into(), String::new(), TEXT) }).collect());

    let (own, base) = l.title(pack, ru);
    let name = if own.is_empty() { base } else { format!("{own}  ·  {base}") };
    const TOP: f32 = 26.0;
    const GAP: f32 = 7.0;
    // шапка и числа стоят рядом с картинкой, остальное — под ней
    let tall = |p: &[Vec<Line>]| p.iter().filter(|p| !p.is_empty()).map(|p| p.iter().map(|l| l.h).sum::<f32>() + GAP).sum::<f32>();
    let art = if l.icon.is_empty() { 0.0 } else { (SIDE * l.cells.1 as f32 / l.cells.0 as f32).clamp(44.0, 118.0) };
    let first = tall(&parts[..2]).max(if art > 0.0 { art + GAP } else { 0.0 });
    let h = TOP + first + tall(&parts[2..]) + 4.0;
    c.fill(Rect::new(x, y, w, h), 5.0, Color(0x0F1114, 1.0));
    c.text(&name, F_BOLD, Rect::new(x + 8.0, y + 4.0, w - 16.0, 20.0), Align::Center, false, tint);
    if art > 0.0 {
        super::art::draw(c, &l.icon, Rect::new(x + 12.0, y + TOP, SIDE, art), 1.0);
    }

    let mut at = y + TOP;
    let mut drawn = false;
    for (n, part) in parts.iter().enumerate() {
        if n == 2 {
            at = y + TOP + first;
        }
        if part.is_empty() {
            continue;
        }
        if drawn {
            let m = x + w / 2.0;
            c.line((m - 70.0, at - GAP / 2.0 + 0.5), (m + 70.0, at - GAP / 2.0 + 0.5), 1.0, Color(0xE0AE4F, 0.28));
        }
        drawn = true;
        for l in part {
            if !l.tag.is_empty() {
                let col = match l.tag.chars().next() {
                    Some('P') => PREFIX,
                    Some('S') => SUFFIX,
                    _ => FAINT,
                };
                c.text(&l.tag, if col.0 == FAINT.0 { F_TINY } else { F_LABEL }, Rect::new(x + 4.0, at, 46.0, l.h), Align::Center, false, col);
                if l.grouped {
                    c.line((x + 45.0, at + 4.0), (x + 45.0, at + l.h - 4.0), 1.5, Color(col.0, 0.45));
                }
            }
            if l.val.is_empty() {
                c.text(&l.text, if l.bold { F_LABEL } else { F_SMALL }, Rect::new(x + 52.0, at, w - 104.0, l.h), Align::Center, true, l.ink);
            } else {
                // подпись серая, число яркое, вместе по центру
                let a = c.measure(&l.text, F_SMALL, w, false).0 + 4.0;
                let b = c.measure(&l.val, F_LABEL, w, false).0;
                let sx = x + (w - a - b) / 2.0;
                c.text(&l.text, F_SMALL, Rect::new(sx, at, a + 2.0, l.h), Align::Left, false, l.ink);
                c.text(&l.val, F_LABEL, Rect::new(sx + a, at, b + 6.0, l.h), Align::Left, false, l.val_ink);
            }
            at += l.h;
        }
        at += GAP;
    }
    y + h
}

/// Варианты «когда выставлено»: код trade2, по-русски, по-английски.
pub const LISTED: [(&str, &str, &str); 6] = [
    ("", "В любое время", "Any time"),
    ("1hour", "За последний час", "Last hour"),
    ("1day", "За последний день", "Last day"),
    ("3days", "За 3 дня", "Last 3 days"),
    ("1week", "За неделю", "Last week"),
    ("2weeks", "За 2 недели", "Last 2 weeks"),
];

/// 75 -> «1:15»
pub fn mmss(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// Возраст ответа; моложе минуты — свежий, пометки нет.
fn old(at: Instant, ru: bool) -> Option<String> {
    let m = at.elapsed().as_secs() / 60;
    (m > 0).then(|| if ru { format!("цена {m} мин назад") } else { format!("{m} min ago") })
}

fn age(min: u64, ru: bool) -> String {
    let p = |n: u64, r: &str, e: &str| format!("{n} {}", if ru { r } else { e });
    match min {
        0 => if ru { "сейчас".into() } else { "now".into() },
        1..=59 => p(min, "мин", "min"),
        60..=1439 => p(min / 60, "ч", "h"),
        _ => p(min / 1440, "дн", "d"),
    }
}

/// Время по часам компьютера, а если это было больше шести часов назад, то с датой.
fn clock(epoch: u64, now: u64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft = (epoch + 11644473600) * 10_000_000;
    let (mut u, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 }, &mut u);
        let _ = SystemTimeToTzSpecificLocalTime(None, &u, &mut l);
    }
    let time = format!("{:02}:{:02}", l.wHour, l.wMinute);
    if now.saturating_sub(epoch) > 6 * 3600 { format!("{:02}.{:02} {time}", l.wDay, l.wMonth) } else { time }
}

fn ru_open_affix(n: u8) -> &'static str {
    match (n % 10, n % 100) {
        (1, m) if m != 11 => "аффикс",
        (2..=4, m) if !(12..=14).contains(&m) => "аффикса",
        _ => "аффиксов",
    }
}

fn rarity_color(i: &Item) -> Color {
    match i.rarity {
        Rarity::Magic => Color(0x9AA0FF, 1.0),
        Rarity::Rare => Color(0xF0DC6E, 1.0),
        Rarity::Unique => Color(0xD9803F, 1.0),
        Rarity::Gem => Color(0x3DBDB2, 1.0),
        Rarity::Currency => Color(0xCDBF9C, 1.0),
        _ => TEXT,
    }
}
