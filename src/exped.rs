//! Стейт-машина режима «Большая экспедиция» (чистый модуль без Win32).
//!
//! Хранит:
//! - текущее состояние (`Idle` / `Armed` / `Placing` / `Detonated` / `HiddenByZone` / `ReadOnlyPreview`);
//! - скрытый стек мин `Vec<Mine>` (LIFO) и единый `last_seen_counter: Option<u8>`;
//! - дедупликацию камней 1-в-1 (без авто-дедупа при наличии `Unknown` слотов);
//! - ручной переключатель `manual_override` на каждой конкретной записи камня;
//! - сводку переносимых рун с золотой короной (повторы считаются только по активным камням);
//! - LRU-кэш на 5 последних карт по уникальному ключу `(area_id, seed)` из `Client.txt`
//!   (с флагом `was_detonated` и защитой от карты друга — у друга всегда другой `seed`).

#[path = "exped_collection.rs"]
pub mod collection;
#[path = "exped_click.rs"]
pub mod click;
#[path = "exped_score.rs"]
pub mod score;
use crate::exped_log::{ZoneEvent, ZoneKey};
use crate::exped_vision::RuneMatch;
use std::collections::{HashMap, HashSet};

pub const LRU_CAP: usize = 5;
pub const LRU_TTL_SEC: u64 = 60 * 60;

/// Режим работы трекера экспедиции.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpedMode {
    Idle,
    /// Режим включён внутри карты, ждём появления `CounterRoi`.
    Armed,
    /// Активная расстановка взрывчатки (`CounterRoi` найден, пул `DIBSection` активен).
    Placing,
    /// Взрывчатка активирована (результат остаётся на экране, пул полных кадров освобождён).
    Detonated,
    /// Игрок вышел с карты в убежище / на карту друга (сессия сохранена в LRU).
    HiddenByZone,
    /// Режим открыт вручную в убежище (read-only просмотр последней сессии, без хука).
    ReadOnlyPreview,
}

impl ExpedMode {
    /// Нужен ли активный хук мыши и пул полных кадров захвата.
    pub fn wants_capture(self) -> bool {
        matches!(self, Self::Placing)
    }

    /// Нужно ли вообще показывать окно оверлея.
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Armed | Self::Placing | Self::Detonated | Self::ReadOnlyPreview)
    }
}

/// Тип содержимого одного слота руны в сохраняемой записи камня.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Known(u64),
    Empty,
    Unknown,
}

impl From<RuneMatch> for SlotKind {
    fn from(m: RuneMatch) -> Self {
        match m {
            RuneMatch::Known { code_hash, .. } => Self::Known(code_hash),
            RuneMatch::Empty => Self::Empty,
            RuneMatch::Unknown { .. } => Self::Unknown,
        }
    }
}

/// Один слот руны на выбранном камне.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRune {
    pub kind: SlotKind,
    pub has_crown: bool,
}

/// Подпись камня 1-в-1 (без внешних крейтов вроде `smallvec`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoneSig {
    pub powered: bool,
    pub runes_ordered: ([u64; 10], u8),
    pub crown_mask: u16,
}

/// Одна запись камня-ремнанта внутри конкретной мины.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoneEntry {
    pub runes: Vec<SlotRune>,
    pub powered: bool,
    /// `None`, если хотя бы один слот `Unknown` — авто-дедуп `DuplicateGrey` запрещён!
    pub sig: Option<StoneSig>,
    pub by_ellipse_fallback: bool,
    /// 0-based индекс известной фиксированной (заблокированной) руны до выбора рецепта.
    pub locked_slot: Option<usize>,
    /// Ручной переключатель на самой записи камня (не сбрасывается при добавлении копий).
    pub manual_override: Option<bool>,
    /// Автоматически определён как 1-в-1 повтор более раннего активного камня.
    pub is_auto_dup: bool,
}

fn infer_locked_slot(runes: &[SlotRune]) -> Option<usize> {
    let mut known_idx = None;
    let mut has_empty = false;
    for (i, sl) in runes.iter().enumerate() {
        match sl.kind {
            SlotKind::Empty => has_empty = true,
            SlotKind::Known(_) if known_idx.is_none() => known_idx = Some(i),
            _ => return None,
        }
    }
    has_empty.then_some(known_idx).flatten()
}

impl StoneEntry {
    pub fn new(runes: Vec<SlotRune>, powered: bool, by_ellipse_fallback: bool) -> Self {
        let sig = build_sig(&runes, powered);
        let locked_slot = infer_locked_slot(&runes);
        Self {
            runes,
            powered,
            sig,
            by_ellipse_fallback,
            locked_slot,
            manual_override: None,
            is_auto_dup: false,
        }
    }

    #[inline]
    pub fn effective_active(&self) -> bool {
        self.manual_override.unwrap_or(!self.is_auto_dup)
    }

    #[inline]
    pub fn is_grey_dup(&self) -> bool {
        !self.effective_active()
    }

    /// 1-based индексы всех слотов с золотой короной (включая пустые и `?`), слева направо.
    pub fn crown_slots(&self) -> Vec<usize> {
        self.runes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.has_crown.then_some(i + 1))
            .collect()
    }

    /// 1-based индексы всех пустых слотов (`Empty`), слева направо.
    pub fn empty_slots(&self) -> Vec<usize> {
        self.runes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.kind == SlotKind::Empty).then_some(i + 1))
            .collect()
    }

    /// 1-based индексы всех нераспознанных слотов (`?`), слева направо.
    pub fn unknown_slots(&self) -> Vec<usize> {
        self.runes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.kind == SlotKind::Unknown).then_some(i + 1))
            .collect()
    }

    /// 1-based индекс известной фиксированной (заблокированной) руны.
    pub fn locked_slot_1based(&self) -> Option<usize> {
        self.locked_slot
            .filter(|&i| i < self.runes.len())
            .map(|i| i + 1)
    }

    /// Неполный реликт: невалидное число слотов, есть `?`, есть пустая корона,
    /// `< 2` непустых слотов или пустой слот перед заполненным.
    pub fn is_incomplete(&self) -> bool {
        if !(2..=10).contains(&self.runes.len()) {
            return true;
        }
        if self
            .runes
            .iter()
            .any(|s| s.kind == SlotKind::Unknown || (s.has_crown && s.kind == SlotKind::Empty))
        {
            return true;
        }
        let non_empty = self
            .runes
            .iter()
            .filter(|s| s.kind != SlotKind::Empty)
            .count();
        if non_empty < 2 {
            return true;
        }
        let last_non_empty = self
            .runes
            .iter()
            .rposition(|s| s.kind != SlotKind::Empty)
            .unwrap();
        self.runes[..=last_non_empty]
            .iter()
            .any(|s| s.kind == SlotKind::Empty)
    }
}

const EMPTY_MARKER: u64 = 0;

pub fn build_sig(runes: &[SlotRune], powered: bool) -> Option<StoneSig> {
    if runes.is_empty() || runes.len() > 10 {
        return None;
    }
    let mut arr = [0u64; 10];
    let mut crown_mask = 0u16;
    for (i, slot) in runes.iter().enumerate() {
        match slot.kind {
            SlotKind::Known(h) => arr[i] = h,
            SlotKind::Empty => arr[i] = EMPTY_MARKER,
            SlotKind::Unknown => return None, // жёсткое правило: Unknown запрещает авто-дедуп
        }
        if slot.has_crown {
            crown_mask |= 1u16 << i;
        }
    }
    Some(StoneSig { powered, runes_ordered: (arr, runes.len() as u8), crown_mask })
}

/// Тип одной записи в стеке мин.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MineKind {
    /// Обычная распознанная мина (может иметь `0` камней — пустая мина!).
    Normal(Vec<StoneEntry>),
    /// Заглушка пропущенной мины при быстром двойном клике (`delta < -1`).
    Placeholder,
}

/// Одна мина в скрытом стеке (LIFO).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mine {
    pub seq: u32,
    pub kind: MineKind,
}

/// Данные одной сессии экспедиции для конкретной карты.
#[cfg_attr(not(feature = "wraemap"), derive(Clone))]
#[derive(Debug)]
pub struct Session {
    collection: collection::Collection,
    pub key: ZoneKey,
    pub mines: Vec<Mine>,
    pub last_seen_counter: Option<u8>,
    pub was_detonated: bool,
    pub has_desync_warn: bool,
    pub last_touched_sec: u64,
    pub next_seq: u32,
}

impl Session {
    fn new(key: ZoneKey, now_sec: u64) -> Self {
        Self {
            collection: Default::default(),
            key,
            mines: Vec::new(),
            last_seen_counter: None,
            was_detonated: false,
            has_desync_warn: false,
            last_touched_sec: now_sec,
            next_seq: 1,
        }
    }

    fn alloc_seq(&mut self) -> u32 {
        let s = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        s
    }

    fn push_mine(&mut self, kind: MineKind, now_sec: u64) {
        let seq = self.alloc_seq();
        self.mines.push(Mine { seq, kind });
        self.last_touched_sec = now_sec;
    }

    fn pop_mines(&mut self, k: usize, now_sec: u64) {
        let take = k.min(self.mines.len());
        let new_len = self.mines.len() - take;
        self.mines.truncate(new_len);
        self.last_touched_sec = now_sec;
    }
}

/// Сводка переносимых рун с золотой короной (Блок 1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrownSummary {
    /// `(code_hash, count)` в порядке первого появления на активных камнях.
    pub known: Vec<(u64, u32)>,
    /// Число слотов для проверки распознавания, включая повторы и пустые места.
    pub total_crowns: u32,
    pub dup_types: u32,
    /// Отдельный нейтральный счётчик нераспознанных корон (`? · N шт.`).
    pub unknown_crowns: u32,
    /// Короны на пустых слотах ещё не настроенного ремнанта.
    pub empty_crowns: u32,
}

impl CrownSummary {
    /// В панели каждая распознанная руна с короной учитывается один раз.
    pub fn unique_crowns(&self) -> usize {
        self.known.len()
    }
}

/// Готовый снимок состояния для отрисовки в `win/exped_ui.rs`.
#[derive(Clone, Debug)]
pub struct ExpedView {
    pub manual: collection::Feedback,
    pub mode: ExpedMode,
    pub area_id: Option<String>,
    pub mine_count: usize,
    pub placeholder_count: usize,
    pub last_counter: Option<u8>,
    pub desync_warn: bool,
    pub crowns: CrownSummary,
    /// Дублирующиеся `code_hash` (`count >= 2`) для мгновенной подсветки в Блоке 2.
    pub dup_hashes: HashSet<u64>,
    pub mines: Vec<Mine>,
}

/// Один элемент очереди pending-кликов (используется `exped_worker` при разрешении `delta < -1`).
#[derive(Clone, Debug)]
pub enum ResolvedMine {
    /// Распознанная мина (список камней; может быть пустым).
    Stones(Vec<StoneEntry>),
    /// Нераспознанная / пропущенная мина.
    Placeholder,
}

/// Главный объект состояния трекера экспедиции.
pub struct ExpedState {
    // Keep one coordinate system for the lifetime of all cached sessions.
    #[cfg(feature = "wraemap")]
    wraemap: bool,
    pub mode: ExpedMode,
    current_zone: Option<ZoneKey>,
    /// В HiddenByZone ждём следующую книгу, даже если предыдущая была пустой.
    resume_logbook: bool,
    active: Option<Session>,
    /// LRU-кэш последних 5 сессий (по убыванию свежести в конце).
    lru: Vec<Session>,
    /// Текущий флаг запроса очистки `pending` (выставляется при уходе из `Placing` или смене карты).
    pub clear_pending_flag: bool,
}

impl Default for ExpedState {
    fn default() -> Self {
        Self::new()
    }
}

impl ExpedState {
    pub fn current_zone(&self) -> Option<&ZoneKey> {
        self.current_zone.as_ref()
    }

    pub fn new() -> Self {
        Self::with_wraemap(true)
    }

    pub fn with_wraemap(_enabled: bool) -> Self {
        Self {
            #[cfg(feature = "wraemap")]
            wraemap: _enabled,
            mode: ExpedMode::Idle,
            current_zone: None,
            resume_logbook: false,
            active: None,
            lru: Vec::new(),
            clear_pending_flag: false,
        }
    }

    pub fn last_seen_counter(&self) -> Option<u8> {
        self.active.as_ref().and_then(|s| s.last_seen_counter)
    }

    pub fn mine_count(&self) -> usize {
        self.active.as_ref().map_or(0, |s| s.mines.len())
    }

    pub fn latest_mine_seq(&self) -> Option<u32> {
        self.active.as_ref().and_then(|s| s.mines.last().map(|m| m.seq))
    }

    pub fn has_mine_seq(&self, seq: u32) -> bool {
        self.active.as_ref().is_some_and(|s| s.mines.iter().any(|m| m.seq == seq))
    }

    /// Проверяет, есть ли в активной сессии хотя бы один камень с точной подписью `sig`.
    pub fn has_stone_sig(&self, sig: StoneSig) -> bool {
        if self.mode != ExpedMode::Placing {
            return false;
        }
        self.active.as_ref().is_some_and(|s| {
            s.mines.iter().any(|m| match &m.kind {
                MineKind::Normal(stones) => stones.iter().any(|st| st.sig == Some(sig)),
                MineKind::Placeholder => false,
            })
        })
    }

    /// Заменяет руны у ранее записанного камня с подписью `old_sig` (и его серых копий),
    /// когда игрок перевыбрал рецепт/награду на уже настроенном ремнанте.
    pub fn try_replace_stone_by_sig(
        &mut self,
        old_sig: StoneSig,
        new_runes: &[SlotRune],
        powered: bool,
        now_sec: u64,
    ) -> bool {
        if self.mode != ExpedMode::Placing || new_runes.is_empty() {
            return false;
        }
        let Some(new_sig) = build_sig(new_runes, powered) else {
            return false;
        };
        if new_sig == old_sig {
            return false;
        }
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        let mut updated = false;
        for m in &mut s.mines {
            let MineKind::Normal(stones) = &mut m.kind else {
                continue;
            };
            for st in stones {
                if st.sig == Some(old_sig) {
                    let prev_lock = st.locked_slot.and_then(|li| match (st.runes.get(li), new_runes.get(li)) {
                        (Some(a), Some(b)) if matches!(a.kind, SlotKind::Known(_)) && a.kind == b.kind => Some(li),
                        _ => None,
                    });
                    st.runes = new_runes.to_vec();
                    st.powered = powered;
                    st.sig = Some(new_sig);
                    st.locked_slot = infer_locked_slot(&st.runes).or(prev_lock);
                    updated = true;
                }
            }
        }
        if updated {
            s.last_touched_sec = now_sec;
            self.recompute_dups();
        }
        updated
    }

    /// Есть ли в текущей активной сессии хотя бы один камень с пустым (`○`) или нераспознанным (`?`) слотом.
    pub fn has_incomplete_stones(&self) -> bool {
        if self.mode != ExpedMode::Placing {
            return false;
        }
        self.active.as_ref().is_some_and(|s| {
            s.mines.iter().any(|m| match &m.kind {
                MineKind::Normal(stones) => stones.iter().any(|st| {
                    st.runes
                        .iter()
                        .any(|r| matches!(r.kind, SlotKind::Empty | SlotKind::Unknown))
                }),
                MineKind::Placeholder => false,
            })
        })
    }

    /// Возвращает множество размеров табличек (`slot_count`), у которых сейчас есть `○` или `?`.
    pub fn incomplete_slot_counts(&self) -> [bool; 11] {
        let mut mask = [false; 11];
        if self.mode != ExpedMode::Placing {
            return mask;
        }
        if let Some(s) = self.active.as_ref() {
            for m in &s.mines {
                if let MineKind::Normal(stones) = &m.kind {
                    for st in stones {
                        if st.runes.len() <= 10
                            && st
                                .runes
                                .iter()
                                .any(|r| matches!(r.kind, SlotKind::Empty | SlotKind::Unknown))
                        {
                            mask[st.runes.len()] = true;
                        }
                    }
                }
            }
        }
        mask
    }

    fn save_active_to_lru(&mut self, now_sec: u64) {
        if let Some(mut s) = self.active.take() {
            s.collection.clear_choice();
            // Пустые сессии без мин не засоряют LRU
            if !s.mines.is_empty() || s.was_detonated {
                s.last_touched_sec = now_sec;
                self.lru.retain(|e| e.key != s.key);
                self.lru.push(s);
                self.prune_lru(now_sec);
            }
        }
    }

    fn take_from_lru(&mut self, key: &ZoneKey, now_sec: u64) -> Option<Session> {
        self.prune_lru(now_sec);
        let pos = self.lru.iter().position(|e| &e.key == key)?;
        let mut s = self.lru.remove(pos);
        s.last_touched_sec = now_sec;
        Some(s)
    }

    fn prune_lru(&mut self, now_sec: u64) {
        self.lru.retain(|s| now_sec.saturating_sub(s.last_touched_sec) <= LRU_TTL_SEC);
        if self.lru.len() > LRU_CAP {
            let drop_n = self.lru.len() - LRU_CAP;
            self.lru.drain(0..drop_n);
        }
    }

    fn set_mode(&mut self, next: ExpedMode) {
        if self.mode == ExpedMode::Placing && next != ExpedMode::Placing {
            self.clear_pending_flag = true;
        }
        self.mode = next;
    }

    /// Переключает режим по `Alt+X` / `✕` / меню трея.
    pub fn toggle(&mut self, now_sec: u64) {
        self.resume_logbook = false;
        match self.mode {
            ExpedMode::Idle => match self.current_zone.clone() {
                None => self.set_mode(ExpedMode::ReadOnlyPreview),
                Some(z) if z.is_hideout() => self.set_mode(ExpedMode::ReadOnlyPreview),
                Some(z) => {
                    if let Some(s) = self.take_from_lru(&z, now_sec) {
                        let next = if s.was_detonated { ExpedMode::Detonated } else { ExpedMode::Armed };
                        self.active = Some(s);
                        self.set_mode(next);
                    } else {
                        self.active = Some(Session::new(z, now_sec));
                        self.set_mode(ExpedMode::Armed);
                    }
                }
            },
            ExpedMode::Armed | ExpedMode::Placing | ExpedMode::Detonated => {
                self.save_active_to_lru(now_sec);
                self.set_mode(ExpedMode::Idle);
            }
            ExpedMode::HiddenByZone | ExpedMode::ReadOnlyPreview => {
                self.set_mode(ExpedMode::Idle);
            }
        }
    }

    /// Обрабатывает событие из `Client.txt`.
    pub fn on_zone_event(&mut self, ev: ZoneEvent, now_sec: u64) {
        match ev {
            ZoneEvent::Disconnected => {
                self.current_zone = None;
                if matches!(self.mode, ExpedMode::Armed | ExpedMode::Placing | ExpedMode::Detonated) {
                    self.resume_logbook = self.active.as_ref().is_some_and(|s| s.key.is_logbook());
                    self.save_active_to_lru(now_sec);
                    self.set_mode(ExpedMode::HiddenByZone);
                }
            }
            ZoneEvent::Entered(key) => {
                let same_active = self.active.as_ref().is_some_and(|s| s.key == key);
                self.current_zone = Some(key.clone());
                self.prune_lru(now_sec);

                match self.mode {
                    ExpedMode::Idle => {
                        // Выключенный пользователем режим сам не всплывает
                    }
                    ExpedMode::Armed | ExpedMode::Placing | ExpedMode::Detonated => {
                        if same_active {
                            return;
                        }
                        self.resume_logbook = self.active.as_ref().is_some_and(|s| s.key.is_logbook());
                        self.save_active_to_lru(now_sec);
                        self.clear_pending_flag = true;
                        if key.is_hideout() || (self.resume_logbook && !key.is_logbook()) {
                            self.set_mode(ExpedMode::HiddenByZone);
                        } else if let Some(s) = self.take_from_lru(&key, now_sec) {
                            let next = if s.was_detonated { ExpedMode::Detonated } else { ExpedMode::Armed };
                            self.active = Some(s);
                            self.set_mode(next);
                        } else {
                            // Прямой переход на другую карту / карту друга: новая чистая сессия (старая в LRU!)
                            self.active = Some(Session::new(key, now_sec));
                            self.set_mode(ExpedMode::Armed);
                        }
                    }
                    ExpedMode::HiddenByZone => {
                        if key.is_hideout() || (self.resume_logbook && !key.is_logbook()) {
                            return;
                        }
                        if let Some(s) = self.take_from_lru(&key, now_sec) {
                            let next = if s.was_detonated { ExpedMode::Detonated } else { ExpedMode::Armed };
                            self.active = Some(s);
                            self.set_mode(next);
                        } else if self.resume_logbook && key.is_logbook() {
                            self.active = Some(Session::new(key, now_sec));
                            self.set_mode(ExpedMode::Armed);
                        }
                    }
                    ExpedMode::ReadOnlyPreview => {
                        if !key.is_hideout() {
                            if let Some(s) = self.take_from_lru(&key, now_sec) {
                                let next = if s.was_detonated { ExpedMode::Detonated } else { ExpedMode::Armed };
                                self.active = Some(s);
                                self.set_mode(next);
                            } else {
                                self.active = Some(Session::new(key, now_sec));
                                self.set_mode(ExpedMode::Armed);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Обрабатывает появление/обновление `CounterRoi` из фонового поллера.
    pub fn on_counter_poll(&mut self, charges: u8, now_sec: u64) {
        if self.mode == ExpedMode::Armed {
            self.set_mode(ExpedMode::Placing);
        } else if self.mode == ExpedMode::Detonated {
            // Ложная детонация или вторая экспедиция на той же карте
            self.set_mode(ExpedMode::Placing);
        }
        if self.mode != ExpedMode::Placing {
            return;
        }
        let Some(s) = self.active.as_mut() else {
            return;
        };
        match s.last_seen_counter {
            None => {
                // Старт посреди экспедиции (например, с 11): просто запоминаем счётчик
                s.last_seen_counter = Some(charges);
                s.last_touched_sec = now_sec;
            }
            Some(prev) => {
                let delta = charges as i32 - prev as i32;
                if delta > 0 {
                    s.pop_mines(delta as usize, now_sec);
                    s.last_seen_counter = Some(charges);
                    self.recompute_dups();
                } else if delta < 0 {
                    // Повторно упавший счётчик без активного клика (пропущенный дабл-клик)
                    for _ in 0..(-delta) {
                        s.push_mine(MineKind::Placeholder, now_sec);
                    }
                    s.has_desync_warn = true;
                    s.last_seen_counter = Some(charges);
                }
            }
        }
    }

    /// Разрешает один или несколько кликов по известному `delta = charges - last_seen_counter`.
    /// `resolved_oldest_first` — распознанные мины (от старой к новой).
    /// Если `(-delta) > resolved_oldest_first.len()`, лишние `placeholder`-мины вставляются
    /// **сначала** (`prepend_placeholders == true`, когда выживший `F1` новее пропущенного клика),
    /// либо **в конец** (`prepend_placeholders == false`, когда пропущен более новый клик).
    pub fn on_click_resolved(
        &mut self,
        new_charges: u8,
        resolved_oldest_first: Vec<ResolvedMine>,
        prepend_placeholders: bool,
        now_sec: u64,
    ) {
        if self.mode == ExpedMode::Armed {
            self.set_mode(ExpedMode::Placing);
        }
        if self.mode != ExpedMode::Placing {
            return;
        }
        let Some(s) = self.active.as_mut() else {
            return;
        };
        let Some(prev) = s.last_seen_counter else {
            s.last_seen_counter = Some(new_charges);
            return;
        };
        let delta = new_charges as i32 - prev as i32;
        if delta == 0 {
            return;
        }
        if delta > 0 {
            s.pop_mines(delta as usize, now_sec);
            s.last_seen_counter = Some(new_charges);
            self.recompute_dups();
            return;
        }

        let need = (-delta) as usize;
        let used = need.min(resolved_oldest_first.len());
        let extra = need.saturating_sub(used);

        let push_resolved = |sess: &mut Session, item: ResolvedMine| match item {
            ResolvedMine::Stones(stones) => sess.push_mine(MineKind::Normal(stones), now_sec),
            ResolvedMine::Placeholder => {
                sess.has_desync_warn = true;
                sess.push_mine(MineKind::Placeholder, now_sec);
            }
        };

        if prepend_placeholders && extra > 0 {
            s.has_desync_warn = true;
            for _ in 0..extra {
                s.push_mine(MineKind::Placeholder, now_sec);
            }
        }
        for item in resolved_oldest_first.into_iter().take(used) {
            push_resolved(s, item);
        }
        if !prepend_placeholders && extra > 0 {
            s.has_desync_warn = true;
            for _ in 0..extra {
                s.push_mine(MineKind::Placeholder, now_sec);
            }
        }

        s.last_seen_counter = Some(new_charges);
        self.recompute_dups();
    }

    /// Подтверждённая детонация (итог остаётся на экране, пул полных кадров освобождается).
    pub fn on_detonated(&mut self, now_sec: u64) {
        if self.mode != ExpedMode::Placing {
            return;
        }
        if let Some(s) = self.active.as_mut() {
            s.was_detonated = true;
            s.last_touched_sec = now_sec;
        }
        self.set_mode(ExpedMode::Detonated);
    }

    /// Кнопка `↩` в оверлее: удаляет последнюю запись ЛОКАЛЬНО без изменения `last_seen_counter`.
    pub fn manual_undo(&mut self, now_sec: u64) {
        if let Some(s) = self.active.as_mut() {
            if !s.mines.is_empty() {
                s.pop_mines(1, now_sec);
                self.recompute_dups();
            }
        }
    }

    /// Кнопка `Сброс` в оверлее: полностью очищает текущую карту и переинициализирует счётчик.
    pub fn manual_reset(&mut self, now_sec: u64) {
        self.clear_pending_flag = true;
        self.revert(true);
        if let Some(s) = self.active.as_mut() {
            s.last_seen_counter = None;
            s.was_detonated = false;
            s.has_desync_warn = false;
            s.last_touched_sec = now_sec;
        }
    }

    /// Переключает ручной override на конкретной записи камня (не влияет на другие копии).
    pub fn toggle_stone_override(&mut self, mine_idx: usize, stone_idx: usize) {
        if let Some(s) = self.active.as_mut() {
            if let Some(Mine { kind: MineKind::Normal(stones), .. }) = s.mines.get_mut(mine_idx) {
                if let Some(st) = stones.get_mut(stone_idx) {
                    let cur = st.effective_active();
                    st.manual_override = Some(!cur);
                }
            }
        }
        self.recompute_dups();
    }

    /// Дозаписывает новые руны в ранее добавленный камень с пустыми слотами `○`
    /// после того, как игрок выбрал рецепт в окне реликта.
    /// Совпадение требует: одинаковое число слотов, одинаковую маску корон, точное совпадение
    /// всех уже известных рун и хотя бы один переход `Empty -> Known`.
    pub fn try_backfill_empty_stone(
        &mut self,
        runes: &[SlotRune],
        powered: bool,
        green_selected: bool,
        now_sec: u64,
    ) -> bool {
        if self.mode != ExpedMode::Placing || runes.is_empty() {
            return false;
        }
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        let new_sig = build_sig(runes, powered);

        // Ищем все неполные камни (`○` или `?`), которые совместимы с новой табличкой
        let mut matches: Vec<(usize, usize, usize /*known_before*/)> = Vec::new();
        for (mi, m) in s.mines.iter().enumerate() {
            let MineKind::Normal(stones) = &m.kind else {
                continue;
            };
            for (si, st) in stones.iter().enumerate() {
                if st.runes.len() != runes.len() {
                    continue;
                }
                let mut ok = true;
                let mut filled_any = false;
                let mut known_before = 0usize;
                let mut had_unknown = false;
                for (old, new_r) in st.runes.iter().zip(runes.iter()) {
                    // Для не-Unknown слотов корона должна совпадать 1-в-1; для Unknown допускаем уточнение короны
                    if old.kind != SlotKind::Unknown && old.has_crown != new_r.has_crown {
                        ok = false;
                        break;
                    }
                    match (old.kind, new_r.kind) {
                        (SlotKind::Known(a), SlotKind::Known(b)) if a == b => known_before += 1,
                        (SlotKind::Known(_), _) => {
                            ok = false;
                            break;
                        }
                        (SlotKind::Empty, SlotKind::Known(_)) => filled_any = true,
                        (SlotKind::Empty, SlotKind::Empty) => {}
                        (SlotKind::Empty, SlotKind::Unknown) => {
                            ok = false;
                            break;
                        }
                        (SlotKind::Unknown, SlotKind::Known(_)) => {
                            had_unknown = true;
                            filled_any = true;
                        }
                        (SlotKind::Unknown, SlotKind::Empty) => {
                            had_unknown = true;
                            filled_any = true;
                        }
                        (SlotKind::Unknown, SlotKind::Unknown) => had_unknown = true,
                    }
                }
                // Если лечим `?`, требуем хотя бы 1 уже совпавшую известную руну (чтобы не перезаписать шум чужой табличкой)
                if ok && filled_any && (!had_unknown || known_before >= 1) {
                    matches.push((mi, si, known_before));
                }
            }
        }
        if matches.is_empty() {
            return false;
        }

        // Если среди совпадений есть камни с >= 1 уже известной руной — предпочитаем их
        let max_known = matches.iter().map(|m| m.2).max().unwrap_or(0);
        if max_known > 0 {
            matches.retain(|m| m.2 == max_known);
        } else {
            // Все слоты были пустые: если табличка ещё не записана в другом камне — обновляем
            // первый (самый ранний) подходящий пустой камень (работает даже когда выбрано 2+ пустых реликта подряд!)
            if let Some(ns) = new_sig {
                let already_exists = s.mines.iter().any(|m| match &m.kind {
                    MineKind::Normal(stones) => stones.iter().any(|st| st.sig == Some(ns)),
                    MineKind::Placeholder => false,
                });
                if already_exists {
                    return false;
                }
            }
            if !green_selected && matches.len() > 1 {
                // Всё равно можно обновить один самый ранний пустой камень, если игрок только что выбрал лут
                matches.truncate(1);
            } else if matches.len() > 1 {
                matches.truncate(1);
            }
        }

        // Если нашлось несколько записей — обновляем только если у них одинаковая старая подпись
        // (например, две мины задели один и тот же пустой камень), иначе не рискуем перепутать два разных камня
        if matches.len() > 1 {
            let first_sig = match &s.mines[matches[0].0].kind {
                MineKind::Normal(stones) => stones[matches[0].1].sig,
                _ => None,
            };
            let all_same = first_sig.is_some()
                && matches.iter().all(|&(mi, si, _)| match &s.mines[mi].kind {
                    MineKind::Normal(stones) => stones[si].sig == first_sig,
                    _ => false,
                });
            if !all_same {
                return false;
            }
        }

        for &(mi, si, _) in &matches {
            if let MineKind::Normal(stones) = &mut s.mines[mi].kind {
                let st = &mut stones[si];
                let prev_lock = st.locked_slot.and_then(|li| match (st.runes.get(li), runes.get(li)) {
                    (Some(a), Some(b)) if matches!(a.kind, SlotKind::Known(_)) && a.kind == b.kind => Some(li),
                    _ => None,
                });
                st.runes = runes.to_vec();
                st.powered = powered;
                st.sig = new_sig;
                st.locked_slot = infer_locked_slot(&st.runes).or(prev_lock);
            }
        }
        s.last_touched_sec = now_sec;
        self.recompute_dups();
        true
    }

    /// Дописывает камень (чья табличка была за кадром при постановке) в конкретную мину `mine_seq`.
    pub fn append_stone_to_mine(&mut self, mine_seq: u32, stone: StoneEntry, now_sec: u64) -> bool {
        if self.mode != ExpedMode::Placing {
            return false;
        }
        let Some(s) = self.active.as_mut() else {
            return false;
        };
        let Some(m) = s.mines.iter_mut().find(|m| m.seq == mine_seq) else {
            return false;
        };
        let MineKind::Normal(stones) = &mut m.kind else {
            return false;
        };
        if let Some(sig) = stone.sig {
            if stones.iter().any(|existing| existing.sig == Some(sig)) {
                return false;
            }
        }
        // Защита от повторного добавления слегка поехавшей копии того же камня
        // (напр. 5 слотов с той же последовательностью 2+ известных рун, что уже есть в этой мине)
        let new_known: Vec<u64> = stone
            .runes
            .iter()
            .filter_map(|r| match r.kind {
                SlotKind::Known(h) => Some(h),
                _ => None,
            })
            .collect();
        if new_known.len() >= 2 {
            let overlaps = stones.iter().any(|ex| {
                let mut shared = 0usize;
                for &h in &new_known {
                    if ex.runes.iter().any(|r| r.kind == SlotKind::Known(h)) {
                        shared += 1;
                    }
                }
                shared >= 2 && shared * 2 >= new_known.len()
            });
            if overlaps {
                return false;
            }
        }
        stones.push(stone);
        s.last_touched_sec = now_sec;
        self.recompute_dups();
        true
    }

    /// Пересчитывает авто-дедуп 1-в-1 камней (строго без `Unknown`) с начала стека
    /// и обновляет флаг предупреждения `has_desync_warn`.
    fn recompute_dups(&mut self) {
        let Some(s) = self.active.as_mut() else {
            return;
        };
        let mut has_placeholder = false;
        let mut seen: HashSet<StoneSig> = HashSet::new();
        for m in &mut s.mines {
            let MineKind::Normal(stones) = &mut m.kind else {
                has_placeholder = true;
                continue;
            };
            for st in stones {
                if let Some(sig) = st.sig {
                    let auto_dup = seen.contains(&sig);
                    st.is_auto_dup = auto_dup;
                    if st.effective_active() {
                        seen.insert(sig);
                    }
                } else {
                    st.is_auto_dup = false;
                }
            }
        }
        s.has_desync_warn = has_placeholder;
    }

    /// Строит снимок `ExpedView` для UI.
    pub fn view(&self) -> ExpedView {
        // В ReadOnlyPreview показываем последнюю сохранённую сессию из LRU
        let sess = self.active.as_ref().or_else(|| {
            if self.mode == ExpedMode::ReadOnlyPreview { self.lru.last() } else { None }
        });

        let Some(s) = sess else {
            return ExpedView {
                manual: Default::default(),
                mode: self.mode,
                area_id: self.current_zone.as_ref().map(|z| z.area_id.clone()),
                mine_count: 0,
                placeholder_count: 0,
                last_counter: None,
                desync_warn: false,
                crowns: CrownSummary::default(),
                dup_hashes: HashSet::new(),
                mines: Vec::new(),
            };
        };

        let mut positions = HashMap::new();
        let mut known = Vec::new();
        let mut unknown_crowns = 0u32;
        let mut empty_crowns = 0u32;
        let mut total_crowns = 0u32;
        let mut placeholder_count = 0usize;

        for m in &s.mines {
            match &m.kind {
                MineKind::Placeholder => placeholder_count += 1,
                MineKind::Normal(stones) => {
                    for st in stones {
                        if !st.effective_active() {
                            continue;
                        }
                        for slot in &st.runes {
                            if !slot.has_crown {
                                continue;
                            }
                            total_crowns += 1;
                            match slot.kind {
                                SlotKind::Known(h) => {
                                    let index = positions.entry(h).or_insert_with(|| {
                                        known.push((h, 0u32));
                                        known.len() - 1
                                    });
                                    known[*index].1 += 1;
                                }
                                SlotKind::Unknown => unknown_crowns += 1,
                                SlotKind::Empty => empty_crowns += 1,
                            }
                        }
                    }
                }
            }
        }

        let dup_hashes: HashSet<u64> = known.iter().filter(|(_, c)| *c >= 2).map(|&(h, _)| h).collect();
        let dup_types = dup_hashes.len() as u32;

        ExpedView {
            manual: s.collection.feedback(),
            mode: self.mode,
            area_id: Some(s.key.area_id.clone()),
            mine_count: s.mines.len(),
            placeholder_count,
            last_counter: s.last_seen_counter,
            desync_warn: s.has_desync_warn,
            crowns: CrownSummary { known, total_crowns, dup_types, unknown_crowns, empty_crowns },
            dup_hashes,
            mines: s.mines.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(area: &str, seed: u64) -> ZoneKey {
        ZoneKey { area_id: area.into(), seed }
    }

    fn stone(runes: &[(SlotKind, bool)], powered: bool) -> StoneEntry {
        let v = runes.iter().map(|&(kind, has_crown)| SlotRune { kind, has_crown }).collect();
        StoneEntry::new(v, powered, false)
    }

    #[test]
    fn mid_run_seed_empty_mine_and_undo_clamp() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Tundra", 1)), 100);
        st.toggle(100);
        assert_eq!(st.mode, ExpedMode::Armed);

        // Старт посреди экспедиции (11 зарядов)
        st.on_counter_poll(11, 101);
        assert_eq!(st.mode, ExpedMode::Placing);
        assert_eq!(st.last_seen_counter(), Some(11));
        assert_eq!(st.mine_count(), 0);

        // Пустая мина (0 камней)
        st.on_click_resolved(10, vec![ResolvedMine::Stones(vec![])], false, 102);
        assert_eq!(st.mine_count(), 1);

        // Откат на большее число, чем в стеке (10 -> 15) — безопасно зажимается в 0
        st.on_counter_poll(15, 103);
        assert_eq!(st.mine_count(), 0);
        assert_eq!(st.last_seen_counter(), Some(15));
    }

    #[test]
    fn symmetric_lifo_for_delta_less_than_minus_one() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Prairie", 1)), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);

        let a = stone(&[(SlotKind::Known(1), true)], false);
        let b = stone(&[(SlotKind::Known(2), true)], false);

        // Случай 1: выживший F1 новее пропущенного клика -> [placeholder, B]
        st.on_click_resolved(13, vec![ResolvedMine::Stones(vec![b.clone()])], true, 12);
        let v = st.view();
        assert_eq!(v.mine_count, 2);
        assert!(v.desync_warn);
        assert!(matches!(v.mines[0].kind, MineKind::Placeholder));
        assert!(matches!(v.mines[1].kind, MineKind::Normal(_)));

        // Откат 1 мины убирает именно B, оставляя placeholder
        st.on_counter_poll(14, 13);
        let v = st.view();
        assert_eq!(v.mine_count, 1);
        assert!(matches!(v.mines[0].kind, MineKind::Placeholder));

        // Случай 2: (-delta) > queue.len(), пропущен более новый -> [A, placeholder]
        st.manual_reset(14);
        st.on_counter_poll(15, 15);
        st.on_click_resolved(12, vec![ResolvedMine::Stones(vec![a])], false, 16);
        let v = st.view();
        assert_eq!(v.mine_count, 3);
        assert!(matches!(v.mines[0].kind, MineKind::Normal(_)));
        assert!(matches!(v.mines[1].kind, MineKind::Placeholder));
        assert!(matches!(v.mines[2].kind, MineKind::Placeholder));
    }

    #[test]
    fn crowns_follow_first_active_slot_after_replace_and_remove() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Wastes", 7)), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);
        let row = |h, id| stone(&[(SlotKind::Known(h), true), (SlotKind::Known(id), false)], false);
        let first = row(90, 1);
        let sig = first.sig.unwrap();
        for (i, entry) in [first, row(5, 2), row(70, 3), row(5, 4)].into_iter().enumerate() {
            st.on_click_resolved(14 - i as u8, vec![ResolvedMine::Stones(vec![entry])], false, 12 + i as u64);
        }
        assert_eq!(st.view().crowns.known, [(90, 1), (5, 2), (70, 1)]);
        assert!(st.view().dup_hashes.contains(&5));
        assert!(st.try_replace_stone_by_sig(sig, &row(70, 1).runes, false, 16));
        assert_eq!(st.view().crowns.known, [(70, 2), (5, 2)]);
        st.toggle_stone_override(0, 0);
        assert_eq!(st.view().crowns.known, [(5, 2), (70, 1)]);
        st.manual_undo(17);
        assert_eq!(st.view().crowns.known, [(5, 1), (70, 1)]);
        assert!(st.view().dup_hashes.is_empty());
    }

    #[test]
    fn dedup_grey_unknown_guard_and_manual_override() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Wastes", 7)), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);

        let s1 = stone(&[(SlotKind::Known(10), true), (SlotKind::Known(20), false)], false);
        let s1_dup = stone(&[(SlotKind::Known(10), true), (SlotKind::Known(20), false)], false);
        let s_other_with_same_crown = stone(&[(SlotKind::Known(10), true), (SlotKind::Known(30), false)], false);

        // 1-я мина: камень s1
        st.on_click_resolved(14, vec![ResolvedMine::Stones(vec![s1])], false, 12);
        // 2-я мина: 1-в-1 повтор s1 -> серый, НЕ даёт дубль короны!
        st.on_click_resolved(13, vec![ResolvedMine::Stones(vec![s1_dup])], false, 13);
        let v = st.view();
        assert_eq!(v.crowns.total_crowns, 1);
        assert_eq!(v.crowns.dup_types, 0);
        match &v.mines[1].kind {
            MineKind::Normal(stones) => assert!(stones[0].is_grey_dup()),
            _ => panic!("expected normal mine"),
        }

        // Ручной toggle на 2-й записи включает её -> появляется дубль короны 10!
        st.toggle_stone_override(1, 0);
        let v = st.view();
        assert_eq!(v.crowns.total_crowns, 2);
        assert_eq!(v.crowns.dup_types, 1);
        assert!(v.dup_hashes.contains(&10));

        // 3-я мина: другой камень с той же короной -> сразу дубль (теперь 3 шт.)
        st.on_click_resolved(12, vec![ResolvedMine::Stones(vec![s_other_with_same_crown])], false, 14);
        assert_eq!(st.view().crowns.total_crowns, 3);
        assert_eq!(st.view().crowns.known, vec![(10, 3)]);
        assert_eq!(st.view().crowns.unique_crowns(), 1);

        // Две разные мины с Unknown слотом НИКОГДА не авто-склеиваются в серый дубль
        let u1 = stone(&[(SlotKind::Unknown, true), (SlotKind::Known(50), false)], false);
        let u2 = stone(&[(SlotKind::Unknown, true), (SlotKind::Known(50), false)], false);
        st.on_click_resolved(11, vec![ResolvedMine::Stones(vec![u1])], false, 15);
        st.on_click_resolved(10, vec![ResolvedMine::Stones(vec![u2])], false, 16);
        let v = st.view();
        assert_eq!(v.crowns.unknown_crowns, 2);
        assert_eq!(v.crowns.unique_crowns(), 1);
        assert_eq!(v.crowns.dup_types, 1); // Unknown не создаёт красный дубль
        match &v.mines[4].kind {
            MineKind::Normal(stones) => assert!(!stones[0].is_grey_dup()),
            _ => panic!("expected normal mine"),
        }
    }

    #[test]
    fn manual_undo_keeps_counter_and_detonated_persists_across_zones() {
        let mut st = ExpedState::new();
        let my_map = z("ExpeditionLogBook_Tundra", 3299587760);
        let friend_map = z("ExpeditionLogBook_Tundra", 1007034222);
        let hideout = z("HideoutBird", 1);

        st.on_zone_event(ZoneEvent::Entered(my_map.clone()), 100);
        st.toggle(100);
        st.on_counter_poll(15, 101);
        let s = stone(&[(SlotKind::Known(77), true)], false);
        st.on_click_resolved(14, vec![ResolvedMine::Stones(vec![s])], false, 102);

        // Ручной undo в оверлее не трогает last_seen_counter
        st.manual_undo(103);
        assert_eq!(st.mine_count(), 0);
        assert_eq!(st.last_seen_counter(), Some(14));

        // Поставили ещё мину и взорвали
        let s2 = stone(&[(SlotKind::Known(88), true)], true);
        st.on_click_resolved(13, vec![ResolvedMine::Stones(vec![s2])], false, 104);
        st.on_detonated(105);
        assert_eq!(st.mode, ExpedMode::Detonated);
        assert!(!st.mode.wants_capture());
        assert_eq!(st.mine_count(), 1);

        // Выход в убежище -> скрыт, кэш сохранён
        st.on_zone_event(ZoneEvent::Entered(hideout.clone()), 110);
        assert_eq!(st.mode, ExpedMode::HiddenByZone);

        // Та же локация с другим seed открывается с отдельной пустой коллекцией.
        st.on_zone_event(ZoneEvent::Entered(friend_map), 120);
        assert_eq!(st.mode, ExpedMode::Armed);
        assert_eq!(st.mine_count(), 0);

        // Возврат в СВОЮ карту -> авто-восстановление в Detonated со всеми минами!
        st.on_zone_event(ZoneEvent::Entered(my_map), 130);
        assert_eq!(st.mode, ExpedMode::Detonated);
        assert_eq!(st.mine_count(), 1);
    }

    #[test]
    fn next_logbook_reopens_only_after_leaving_with_panel_open() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Tundra", 1)), 1);
        assert_eq!(st.mode, ExpedMode::Idle);
        st.toggle(2);
        st.on_zone_event(ZoneEvent::Entered(z("HideoutBird", 2)), 3);
        st.on_zone_event(ZoneEvent::Entered(z("MapWharf", 3)), 4);
        assert_eq!(st.mode, ExpedMode::HiddenByZone);
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Prairie", 4)), 5);
        assert_eq!(st.mode, ExpedMode::Armed);
        assert_eq!(st.mine_count(), 0);
        st.on_zone_event(ZoneEvent::Disconnected, 6);
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Wastes", 5)), 7);
        assert_eq!(st.mode, ExpedMode::Armed);
        st.toggle(8);
        st.on_zone_event(ZoneEvent::Entered(z("HideoutBird", 2)), 9);
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Tundra", 6)), 10);
        assert_eq!(st.mode, ExpedMode::Idle);
    }

    #[test]
    fn manual_toggle_in_hideout_shows_readonly_preview() {
        let mut st = ExpedState::new();
        let my_map = z("ExpeditionLogBook_Prairie", 555);
        let hideout = z("HideoutBird", 1);
        st.on_zone_event(ZoneEvent::Entered(my_map), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);
        st.on_click_resolved(14, vec![ResolvedMine::Stones(vec![stone(&[(SlotKind::Known(9), true)], false)])], false, 12);

        st.on_zone_event(ZoneEvent::Entered(hideout), 20);
        assert_eq!(st.mode, ExpedMode::HiddenByZone);
        st.toggle(21);
        assert_eq!(st.mode, ExpedMode::Idle);
        st.toggle(22);
        assert_eq!(st.mode, ExpedMode::ReadOnlyPreview);
        assert!(!st.mode.wants_capture());
        assert_eq!(st.view().mine_count, 1);
    }

    #[test]
    fn backfill_empty_stone_and_append_tracked_offscreen_stone() {
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Tundra", 42)), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);

        // Мина #1: неполный камень с 3 пустыми слотами (один с короной) и 1 фиксированной руной 99
        let partial = stone(
            &[
                (SlotKind::Empty, false),
                (SlotKind::Empty, false),
                (SlotKind::Empty, true),
                (SlotKind::Known(99), false),
            ],
            false,
        );
        st.on_click_resolved(14, vec![ResolvedMine::Stones(vec![partial])], false, 12);
        assert!(st.has_incomplete_stones());
        assert_eq!(st.view().crowns.empty_crowns, 1);

        // Чужая табличка с другой фиксированной руной не должна подходить
        let wrong = vec![
            SlotRune { kind: SlotKind::Known(1), has_crown: false },
            SlotRune { kind: SlotKind::Known(2), has_crown: false },
            SlotRune { kind: SlotKind::Known(3), has_crown: true },
            SlotRune { kind: SlotKind::Known(88), has_crown: false },
        ];
        assert!(!st.try_backfill_empty_stone(&wrong, false, false, 13));

        // Игрок выбрал лут — пустые слоты заполнились, корона и руна 99 совпали
        let filled = vec![
            SlotRune { kind: SlotKind::Known(11), has_crown: false },
            SlotRune { kind: SlotKind::Known(22), has_crown: false },
            SlotRune { kind: SlotKind::Known(33), has_crown: true },
            SlotRune { kind: SlotKind::Known(99), has_crown: false },
        ];
        assert!(st.try_backfill_empty_stone(&filled, false, false, 14));
        assert!(!st.has_incomplete_stones());
        let v = st.view();
        assert_eq!(v.crowns.empty_crowns, 0);
        assert_eq!(v.crowns.known, vec![(33, 1)]);

        // Мина #2: пустая (табличка была за кадром), затем трекер дописывает её по seq
        st.on_click_resolved(13, vec![ResolvedMine::Stones(vec![])], false, 15);
        let seq2 = st.latest_mine_seq().unwrap();
        let off = stone(&[(SlotKind::Known(33), true), (SlotKind::Known(44), false)], false);
        assert!(st.append_stone_to_mine(seq2, off.clone(), 16));
        // Повторное добавление той же таблички в ту же мину игнорируется
        assert!(!st.append_stone_to_mine(seq2, off, 17));
        let v2 = st.view();
        assert_eq!(v2.crowns.dup_types, 1); // корона 33 теперь ×2!
        assert!(v2.dup_hashes.contains(&33));

        // Мина #3: 1-я руна не распознана (`?`), долечивается следующим чистым кадром!
        let blurry = stone(
            &[
                (SlotKind::Unknown, false),
                (SlotKind::Known(101), false),
                (SlotKind::Known(102), true),
            ],
            false,
        );
        st.on_click_resolved(12, vec![ResolvedMine::Stones(vec![blurry])], false, 18);
        assert!(st.has_incomplete_stones());
        let sharp = vec![
            SlotRune { kind: SlotKind::Known(100), has_crown: true },
            SlotRune { kind: SlotKind::Known(101), has_crown: false },
            SlotRune { kind: SlotKind::Known(102), has_crown: true },
        ];
        assert!(st.try_backfill_empty_stone(&sharp, false, false, 19));
        assert!(!st.has_incomplete_stones());
        let v3 = st.view();
        assert!(v3.crowns.known.iter().any(|&(h, c)| h == 100 && c == 1));

        // Перевыбор рецепта на уже полностью заполненном камне #3 (меняются все руны)
        let old_sig = build_sig(&sharp, false).unwrap();
        assert!(st.has_stone_sig(old_sig));
        let re_picked = vec![
            SlotRune { kind: SlotKind::Known(200), has_crown: true },
            SlotRune { kind: SlotKind::Known(201), has_crown: false },
            SlotRune { kind: SlotKind::Known(202), has_crown: true },
        ];
        assert!(st.try_replace_stone_by_sig(old_sig, &re_picked, false, 20));
        assert!(!st.has_stone_sig(old_sig));
        let v4 = st.view();
        assert!(!v4.crowns.known.iter().any(|&(h, _)| h == 100));
        assert!(v4.crowns.known.iter().any(|&(h, c)| h == 200 && c == 1));
        assert!(v4.crowns.known.iter().any(|&(h, c)| h == 202 && c == 1));
    }

    #[test]
    fn stone_entry_preserves_slot_order_empty_crowns_unknown_crowns_and_lock() {
        // 8-слотовый камень: 2 короны (слот #3 пустой с короной, слот #6 заполненный с короной) + 1 фиксированная руна (#6)
        let eight = stone(
            &[
                (SlotKind::Empty, false),
                (SlotKind::Empty, false),
                (SlotKind::Empty, true),
                (SlotKind::Empty, false),
                (SlotKind::Empty, false),
                (SlotKind::Known(600), true),
                (SlotKind::Empty, false),
                (SlotKind::Empty, false),
            ],
            true,
        );
        assert_eq!(eight.runes.len(), 8);
        assert_eq!(eight.crown_slots(), vec![3, 6]);
        assert_eq!(eight.empty_slots(), vec![1, 2, 3, 4, 5, 7, 8]);
        assert!(eight.unknown_slots().is_empty());
        assert_eq!(eight.locked_slot_1based(), Some(6));
        assert!(eight.is_incomplete());
        assert_eq!(eight.sig.unwrap().crown_mask, (1 << 2) | (1 << 5));

        // `?` с короной не теряет корону и индекс слота
        let unk = stone(
            &[
                (SlotKind::Known(10), false),
                (SlotKind::Unknown, true),
                (SlotKind::Empty, true),
                (SlotKind::Known(20), false),
            ],
            false,
        );
        assert_eq!(unk.crown_slots(), vec![2, 3]);
        assert_eq!(unk.empty_slots(), vec![3]);
        assert_eq!(unk.unknown_slots(), vec![2]);
        assert_eq!(unk.locked_slot_1based(), None);
        assert!(unk.is_incomplete());
        assert!(unk.sig.is_none());

        // Прогон через ExpedState::view() сохраняет порядок слотов и счётчики корон
        let mut st = ExpedState::new();
        st.on_zone_event(ZoneEvent::Entered(z("ExpeditionLogBook_Tundra", 77)), 10);
        st.toggle(10);
        st.on_counter_poll(15, 11);
        st.on_click_resolved(14, vec![ResolvedMine::Stones(vec![eight.clone()])], false, 12);
        st.on_click_resolved(13, vec![ResolvedMine::Stones(vec![unk.clone()])], false, 13);
        let v = st.view();
        assert_eq!(v.crowns.known, vec![(600, 1)]);
        assert_eq!(v.crowns.empty_crowns, 2);
        assert_eq!(v.crowns.unknown_crowns, 1);
        assert_eq!(v.crowns.total_crowns, 4);
        let MineKind::Normal(s0) = &v.mines[0].kind else { panic!() };
        assert_eq!(s0[0].runes, eight.runes);
        assert_eq!(s0[0].crown_slots(), vec![3, 6]);
        assert_eq!(s0[0].locked_slot_1based(), Some(6));
        let MineKind::Normal(s1) = &v.mines[1].kind else { panic!() };
        assert_eq!(s1[0].runes, unk.runes);
        assert_eq!(s1[0].crown_slots(), vec![2, 3]);
    }
}
